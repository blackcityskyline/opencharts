/**
 * The stepping engine (docs/ROADMAP.md → 56.3), the browser half.
 *
 * `server/fixtures/stepper/cases.json` is read by this module's test and by
 * `server/crates/oc-core/src/stepper.rs`: one set of arithmetic, two languages.
 * The server runs the same engine for backtests and the lab.
 *
 * Replay moves one *step* at a time (the finest data a source has) while the
 * chart may show any of the intraday timeframes. The forming bar is built from
 * the steps seen so far; a bar reaches the closed list only when a step from a
 * later bucket arrives, which is what makes "no look-ahead" structural. Steps
 * sit on the step interval's own grid; a tick feed is aggregated to one-second
 * steps by the caller. Buckets are whole seconds from the epoch, so week and
 * month frames (not a whole number of seconds) are refused.
 */

export interface Bar {
  /** Bucket start, in epoch seconds. */
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
}

export type Outcome = "extended" | "closed";

export const DEFAULT_LIMIT = 500;

function checkBar(bar: Bar): void {
  // A millisecond timestamp would bucket every step on its own.
  if (!Number.isInteger(bar.time) || Math.abs(bar.time) > 1e11) {
    throw new Error("`time` is not a whole second in the epoch");
  }
  for (const [name, value] of [
    ["open", bar.open],
    ["high", bar.high],
    ["low", bar.low],
    ["close", bar.close],
    ["volume", bar.volume],
  ] as const) {
    if (!Number.isFinite(value) || value < 0) {
      throw new Error(`\`${name}\` is not a finite non-negative number`);
    }
  }
  if (bar.high < bar.low) throw new Error("`high` is below `low`");
  if (bar.high < bar.open || bar.high < bar.close) {
    throw new Error("`high` is below the open or close");
  }
  if (bar.low > bar.open || bar.low > bar.close) {
    throw new Error("`low` is above the open or close");
  }
}

function align(time: number, seconds: number): number {
  return Math.floor(time / seconds) * seconds;
}

/** One replay cursor: a chart timeframe built from the steps pushed so far. */
export class Stepper {
  readonly stepSeconds: number;
  readonly chartSeconds: number;
  private readonly limit: number;
  private formingBar: Bar | null = null;
  private closedBars: Bar[] = [];
  private last = Number.NEGATIVE_INFINITY;

  /** The chart must be the step or a multiple of it. */
  constructor(stepSeconds: number, chartSeconds: number, limit = DEFAULT_LIMIT) {
    if (!Number.isInteger(stepSeconds) || !Number.isInteger(chartSeconds)) {
      throw new Error("intervals must be whole seconds");
    }
    if (!(stepSeconds > 0) || !(chartSeconds > 0)) {
      throw new Error("intervals must be positive");
    }
    if (chartSeconds < stepSeconds || chartSeconds % stepSeconds !== 0) {
      throw new Error(`a ${chartSeconds}s chart cannot be built from ${stepSeconds}s steps`);
    }
    if (chartSeconds > 86_400) {
      // A week or a month is not a whole number of seconds from the epoch.
      throw new Error("a chart longer than a day needs calendar bucketing, not whole seconds");
    }
    if (!Number.isInteger(limit) || limit < 1) throw new Error("`limit` must be a positive integer");
    this.stepSeconds = stepSeconds;
    this.chartSeconds = chartSeconds;
    this.limit = limit;
  }

  /** The chart's forming bar: not closed, and the only bar that still moves. */
  forming(): Bar | null {
    return this.formingBar ? { ...this.formingBar } : null;
  }

  /** Bars whose bucket is complete, oldest first. */
  closed(): Bar[] {
    // A copy: handing out the live list would let a render pass splice the
    // engine's state, which Rust's `&[Bar]` makes impossible.
    return this.closedBars.slice();
  }

  /** The last step's time, i.e. where the replay cursor is. */
  cursor(): number | null {
    return this.last === Number.NEGATIVE_INFINITY ? null : this.last;
  }

  /** Advance one step. Replay only moves forward. */
  push(bar: Bar): Outcome {
    checkBar(bar);
    if (bar.time % this.stepSeconds !== 0) {
      throw new Error(`step at ${bar.time} is not on the ${this.stepSeconds}s grid`);
    }
    if (bar.time <= this.last) {
      throw new Error(`step at ${bar.time} does not follow the cursor at ${this.last}`);
    }
    this.last = bar.time;
    const bucket = align(bar.time, this.chartSeconds);
    if (this.formingBar && this.formingBar.time === bucket) {
      const forming = this.formingBar;
      forming.high = Math.max(forming.high, bar.high);
      forming.low = Math.min(forming.low, bar.low);
      forming.close = bar.close;
      forming.volume += bar.volume;
      return "extended";
    }
    let outcome: Outcome = "extended";
    if (this.formingBar) {
      // A gap closes the bar too: a missing minute is not a zero bar.
      this.closedBars.push(this.formingBar);
      if (this.closedBars.length > this.limit) this.closedBars.shift();
      outcome = "closed";
    }
    this.formingBar = { ...bar, time: bucket };
    return outcome;
  }
}

export type Side = "long" | "short";
export type Order = "worst_case" | "best_case" | "finer";
export type Touch = "stop" | "target";

export interface IntraFill {
  /** `null` when the step touched neither level. */
  touch: Touch | null;
  /**
   * The rule that decided. `worst_case` when `finer` had nothing to read, or
   * when one finer bar touched both levels; a sole touch keeps the rule as
   * asked and says so with `finerUsed: false`.
   */
  rule: Order;
  finerUsed: boolean;
  /** `finer` was asked for and the finer data did not decide the answer. */
  partial: boolean;
}

function touched(step: Bar, side: Side, stop: number, target: number): [boolean, boolean] {
  return side === "long"
    ? [step.low <= stop, step.high >= target]
    : [step.high >= stop, step.low <= target];
}

/**
 * Resolve one step against a stop and a target. `finer` holds the next finer
 * data for that step only; it decides the order and must agree with the step,
 * or this throws instead of guessing.
 */
export function resolveStep(
  step: Bar,
  stepSeconds: number,
  side: Side,
  stop: number,
  target: number,
  rule: Order,
  finer: Bar[] = [],
): IntraFill {
  checkBar(step);
  if (!Number.isInteger(stepSeconds) || stepSeconds <= 0) {
    throw new Error("`stepSeconds` must be a positive whole number");
  }
  if (!(stop > 0) || !(target > 0)) throw new Error("stop and target must be positive prices");
  if (side === "long" ? !(stop < target) : !(stop > target)) {
    throw new Error(`a ${side} position's stop and target are on the wrong sides`);
  }
  const [stopHit, targetHit] = touched(step, side, stop, target);
  if (!stopHit && !targetHit) return { touch: null, rule, finerUsed: false, partial: false };
  if (stopHit && !targetHit) return { touch: "stop", rule, finerUsed: false, partial: false };
  if (targetHit && !stopHit) return { touch: "target", rule, finerUsed: false, partial: false };
  // Both levels are inside the step: only now does the finer data matter, and
  // a slice supplied for it is checked for being the right slice.
  if (rule === "finer") {
    const end = step.time + stepSeconds;
    let previous = Number.NEGATIVE_INFINITY;
    for (const bar of finer) {
      checkBar(bar);
      if (bar.time < step.time || bar.time >= end) {
        throw new Error(`a finer bar at ${bar.time} is outside the step's window`);
      }
      if (bar.time < previous) throw new Error("finer bars are not in time order");
      previous = bar.time;
    }
  }
  if (rule === "worst_case") return { touch: "stop", rule, finerUsed: false, partial: false };
  if (rule === "best_case") return { touch: "target", rule, finerUsed: false, partial: false };
  if (finer.length === 0) {
    return { touch: "stop", rule: "worst_case", finerUsed: false, partial: true };
  }
  for (const bar of finer) {
    const [barStop, barTarget] = touched(bar, side, stop, target);
    if (!barStop && !barTarget) continue;
    if (barStop && barTarget) {
      // One finer bar is as blind as the step; the default applies inside it.
      return { touch: "stop", rule: "worst_case", finerUsed: true, partial: false };
    }
    return { touch: barStop ? "stop" : "target", rule, finerUsed: true, partial: false };
  }
  // A fetch can return fewer ticks than the minute holds; data that does not
  // explain the step is partial, not proof of the opposite.
  return { touch: "stop", rule: "worst_case", finerUsed: false, partial: true };
}

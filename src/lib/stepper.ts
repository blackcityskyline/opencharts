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
 * steps by the caller. Intraday buckets on a whole hour sit on the epoch grid;
 * H4/H12, daily, weekly and monthly buckets follow the instrument's own open
 * (17:00 or 18:00 New York for forex, CFD and futures, UTC midnight for crypto),
 * so a replayed bar equals the broker's own bar across a DST change (56.4a).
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

/** Where the instrument's trading day opens (ROADMAP 56.4a). */
export type Anchor = "calendar_day" | "futures_day" | "utc_day";

export const DEFAULT_LIMIT = 500;

const NEW_YORK = "America/New_York";
const NEW_YORK_OPEN_HOUR: Record<Exclude<Anchor, "utc_day">, number> = {
  calendar_day: 17,
  futures_day: 18,
};

/** `{year, month, day, hour, minute, second}` in one IANA zone. */
interface Fields {
  y: number;
  m: number;
  d: number;
  hour: number;
  minute: number;
  second: number;
}

const formatters = new Map<string, Intl.DateTimeFormat>();

function fields(time: number, timeZone: string): Fields {
  let formatter = formatters.get(timeZone);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat("en-US", {
      timeZone,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hourCycle: "h23",
    });
    formatters.set(timeZone, formatter);
  }
  const parts = formatter.formatToParts(new Date(time * 1000));
  const value = (kind: string) => Number(parts.find((part) => part.type === kind)?.value ?? 0);
  return {
    y: value("year"),
    m: value("month"),
    d: value("day"),
    hour: value("hour"),
    minute: value("minute"),
    second: value("second"),
  };
}

/** The zone's offset from UTC at that instant, in seconds. */
function offset(time: number, timeZone: string): number {
  const f = fields(time, timeZone);
  return Date.UTC(f.y, f.m - 1, f.d, f.hour, f.minute, f.second) / 1000 - time;
}

/** A civil local time in a zone, as epoch seconds; DST changes are at 02:00. */
function zoned(y: number, m: number, d: number, hour: number, timeZone: string): number {
  const guess = Date.UTC(y, m - 1, d, hour, 0, 0) / 1000;
  const first = offset(guess, timeZone);
  const second = offset(guess - first, timeZone);
  return guess - second;
}

interface CivilDate {
  y: number;
  m: number;
  d: number;
}

function civil(f: Fields): CivilDate {
  return { y: f.y, m: f.m, d: f.d };
}

function addDays(date: CivilDate, days: number): CivilDate {
  const shifted = new Date(Date.UTC(date.y, date.m - 1, date.d + days));
  return { y: shifted.getUTCFullYear(), m: shifted.getUTCMonth() + 1, d: shifted.getUTCDate() };
}

function weekday(date: CivilDate): number {
  return new Date(Date.UTC(date.y, date.m - 1, date.d)).getUTCDay();
}

function dayOpen(date: CivilDate, hour: number, timeZone: string): number {
  return zoned(date.y, date.m, date.d, hour, timeZone);
}

function align(time: number, seconds: number): number {
  return Math.floor(time / seconds) * seconds;
}

function utcBucket(time: number, chart: number): number {  if (chart <= 43_200) return align(time, chart);
  if (chart === 86_400) return align(time, chart);
  if (chart === 604_800) {
    const days = Math.floor(time / 86_400);
    const sunday = (((days + 4) % 7) + 7) % 7;
    return (days - sunday) * 86_400;
  }
  if (chart >= 2_592_000 && chart % 2_592_000 === 0) {
    const months = chart / 2_592_000;
    const date = new Date(time * 1000);
    const index = date.getUTCFullYear() * 12 + date.getUTCMonth();
    const first = Math.floor(index / months) * months;
    const year = Math.floor(first / 12);
    const month = ((first % 12) + 12) % 12;
    return Date.UTC(year, month, 1) / 1000;
  }
  return align(time, chart);
}

function marketBucket(time: number, chart: number, hour: number): number {
  const f = fields(time, NEW_YORK);
  let date = civil(f);
  if (f.hour < hour) date = addDays(date, -1);
  if (chart <= 43_200) {
    const open = dayOpen(date, hour, NEW_YORK);
    return open + Math.floor((time - open) / chart) * chart;
  }
  if (chart === 86_400) return dayOpen(date, hour, NEW_YORK);
  if (chart === 604_800) {
    // A week starts at the Sunday open, as the venue's W1 bar does.
    return dayOpen(addDays(date, -weekday(date)), hour, NEW_YORK);
  }
  if (chart >= 2_592_000 && chart % 2_592_000 === 0) {
    // The monthly bar starts on the trading day labelled the 1st, which opens
    // on the last calendar day of the previous month.
    const months = chart / 2_592_000;
    const label = addDays(date, 1);
    const index = label.y * 12 + (label.m - 1);
    const first = Math.floor(index / months) * months;
    const year = Math.floor(first / 12);
    const month = ((first % 12) + 12) % 12;
    const firstDay = { y: year, m: month + 1, d: 1 };
    // The monthly bar opens on the trading day labelled the 1st. When that is
    // a Saturday or Sunday, its session opens on the Sunday, not on Friday's
    // close (the venue has no Saturday session).
    let open = addDays(firstDay, -1);
    while (weekday(open) === 5 || weekday(open) === 6) open = addDays(open, 1);
    return dayOpen(open, hour, NEW_YORK);
  }
  return align(time, chart);
}

/**
 * The bucket a step belongs to. Intraday buckets on a whole hour are the same
 * grid as the epoch; H4/H12, daily, weekly and monthly buckets follow the
 * instrument's own open.
 */
export function bucketStart(time: number, chartSeconds: number, anchor: Anchor): number {
  if (anchor !== "utc_day" && anchor !== "calendar_day" && anchor !== "futures_day") {
    throw new Error(`unknown anchor ${String(anchor)}`);
  }
  // A chart that divides an hour sits on the same grid as the live chart's
  // epoch aggregation; the app's 45m ladder is epoch-aligned on both sides.
  if (chartSeconds <= 3_600) return align(time, chartSeconds);
  if (anchor === "utc_day") return utcBucket(time, chartSeconds);
  return marketBucket(time, chartSeconds, NEW_YORK_OPEN_HOUR[anchor]);
}

/** The anchor from the symbol's spec, falling back to its category/source. */
export function anchorForSymbol(symbol?: {
  category?: string;
  market?: string;
  source?: string;
  rolloverAnchor?: string;
}): Anchor {
  const explicit = symbol?.rolloverAnchor;
  if (explicit === "calendar_day" || explicit === "futures_day" || explicit === "utc_day") {
    return explicit;
  }
  if (!symbol) return "utc_day";
  const category = (symbol.category ?? "").toUpperCase();
  if (category.includes("CRYPTO") || symbol?.source === "binance" || symbol?.source === "bybit") {
    return "utc_day";
  }
  if (category.includes("FUTURE")) return "futures_day";
  return "calendar_day";
}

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

/** One replay cursor: a chart timeframe built from the steps pushed so far. */
export class Stepper {
  readonly stepSeconds: number;
  readonly chartSeconds: number;
  readonly anchor: Anchor;
  private readonly limit: number;
  private formingBar: Bar | null = null;
  private closedBars: Bar[] = [];
  private last = Number.NEGATIVE_INFINITY;
  private bucketFrom = Number.NaN;
  private bucketTo = Number.NaN;
  private bucketValue = Number.NaN;

  /** The chart must be the step or a multiple of it. */
  constructor(
    stepSeconds: number,
    chartSeconds: number,
    limit = DEFAULT_LIMIT,
    anchor: Anchor = "utc_day",
  ) {
    if (!Number.isInteger(stepSeconds) || !Number.isInteger(chartSeconds)) {
      throw new Error("intervals must be whole seconds");
    }
    if (!(stepSeconds > 0) || !(chartSeconds > 0)) {
      throw new Error("intervals must be positive");
    }
    if (chartSeconds < stepSeconds || chartSeconds % stepSeconds !== 0) {
      throw new Error(`a ${chartSeconds}s chart cannot be built from ${stepSeconds}s steps`);
    }
    if (!Number.isInteger(limit) || limit < 1) throw new Error("`limit` must be a positive integer");
    this.stepSeconds = stepSeconds;
    this.chartSeconds = chartSeconds;
    this.limit = limit;
    this.anchor = anchor;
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
    // Steps are monotonic, so a bucket is computed once and then reused until
    // the step leaves its range; `Intl` is far too slow for every bar.
    let bucket: number;
    if (bar.time >= this.bucketFrom && bar.time < this.bucketTo) {
      bucket = this.bucketValue;
    } else {
      bucket = bucketStart(bar.time, this.chartSeconds, this.anchor);
      const next = bucketStart(bucket + this.chartSeconds, this.chartSeconds, this.anchor);
      this.bucketFrom = bucket;
      this.bucketTo = next > bucket ? next : Number.NaN;
      this.bucketValue = bucket;
    }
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

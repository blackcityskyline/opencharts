/**
 * Stateful technical indicators for scripts (`docs/INDICATOR_SDK.md` → `ta`).
 *
 * Every function is created once in `setup`, advances once per bar, and is
 * rollback-safe: `checkpoint()` before a bar is re-run, `rollback()` restores
 * the exact state and output length from before that run. The maths match
 * `src/lib/indicators.ts` on closed bars; the tests pin that against a real
 * Binance fixture.
 *
 * NaN (Pine's `na`) in the source yields NaN for that bar and leaves the state
 * untouched, so a gap does not poison every later value.
 */
import { Series } from "./series";

export type Source = Series | number;

function value(source: Source, k = 0): number {
  return typeof source === "number" ? source : source.at(k);
}

function lengthOf(length: number): number {
  const n = Math.floor(length);
  if (!Number.isFinite(n) || n < 1) throw new RangeError("length must be a positive integer");
  return n;
}

/** Anything the runtime advances once per bar; `TaSet` owns the list. */
export interface TaRegistry {
  register(instance: TaSeries): void;
}

/** Base of one incremental indicator: one output value per bar, NaN warm-up. */
export abstract class TaSeries {
  readonly output = new Series();
  protected state: number[] = [];
  private saved: number[] = [];
  private savedLength = 0;
  private savedLastRevision = -1;
  private lastRevision = -1;

  constructor(registry: TaRegistry) {
    registry.register(this);
  }

  checkpoint(): void {
    this.saved = this.state.slice();
    this.savedLength = this.output.length;
    this.savedLastRevision = this.lastRevision;
  }

  rollback(): void {
    this.state = this.saved.slice();
    this.output.truncate(this.savedLength);
    this.lastRevision = this.savedLastRevision;
  }

  advance(): void {
    // A higher-timeframe source changes once per HTF bar; the indicator then
    // carries its previous value on the base bars in between, so an EMA over a
    // 1h series is the 1h EMA, not an EMA over 12 repeated values each hour.
    const revision = this.sourceRevision();
    if (revision === this.lastRevision) {
      this.output.push(this.output.length ? this.output.at(0) : Number.NaN);
      return;
    }
    this.lastRevision = revision;
    this.output.push(this.step());
  }

  /** Sum of the source lengths: any push raises it, a rollback lowers it. */
  protected abstract sourceRevision(): number;

  protected abstract step(): number;
}

function revisionOf(source: Source): number {
  // A scalar source is re-read every bar, so it always counts as a new revision.
  return typeof source === "number" ? Number.NaN : source.length;
}

/** The set of indicators one script run advances, in creation order. */
export class TaSet implements TaRegistry {
  private readonly instances: TaSeries[] = [];

  register(instance: TaSeries): void {
    this.instances.push(instance);
  }

  clear(): void {
    this.instances.length = 0;
  }

  checkpoint(): void {
    for (const instance of this.instances) instance.checkpoint();
  }

  rollback(): void {
    for (const instance of this.instances) instance.rollback();
  }

  advance(): void {
    for (const instance of this.instances) instance.advance();
  }
}

class Sma extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    this.state.push(v);
    if (this.state.length > this.length) this.state.shift();
    if (this.state.length < this.length) return Number.NaN;
    let sum = 0;
    for (const item of this.state) sum += item;
    return sum / this.length;
  }
}

class Ema extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  private readonly alpha: number;

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
    rma = false,
  ) {
    super(registry);
    this.alpha = rma ? 1 / length : 2 / (length + 1);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    // state: [seed sum, seen count, previous value]
    const [sum, seen, previous] = this.state;
    if ((seen ?? 0) < this.length) {
      const nextSum = (sum ?? 0) + v;
      const nextSeen = (seen ?? 0) + 1;
      const seed = nextSeen === this.length ? nextSum / this.length : Number.NaN;
      this.state = [nextSum, nextSeen, seed];
      return seed;
    }
    const next = v * this.alpha + previous! * (1 - this.alpha);
    this.state = [sum!, seen!, next];
    return next;
  }
}

class Wma extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    this.state.push(v);
    if (this.state.length > this.length) this.state.shift();
    if (this.state.length < this.length) return Number.NaN;
    let weighted = 0;
    let weights = 0;
    for (let index = 0; index < this.state.length; index++) {
      const weight = index + 1;
      weighted += this.state[index]! * weight;
      weights += weight;
    }
    return weighted / weights;
  }
}

/** Wilder's RSI average: neutral 50 when both averages are zero. */
function rsiFrom(avgGain: number, avgLoss: number): number {
  if (avgLoss === 0) return avgGain === 0 ? 50 : 100;
  return 100 - 100 / (1 + avgGain / avgLoss);
}

class Rsi extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    // state: [avg gain, avg loss, previous close, changes seen]
    const [avgGain, avgLoss, previous, seen] = this.state;
    if (!Number.isFinite(v)) return Number.NaN;
    if (previous === undefined || Number.isNaN(previous)) {
      this.state = [0, 0, v, 0];
      return Number.NaN;
    }
    const change = v - previous;
    const gain = change > 0 ? change : 0;
    const loss = change < 0 ? -change : 0;
    const nextSeen = (seen ?? 0) + 1;
    if (nextSeen < this.length) {
      this.state = [(avgGain ?? 0) + gain, (avgLoss ?? 0) + loss, v, nextSeen];
      return Number.NaN;
    }
    if (nextSeen === this.length) {
      const gainAvg = ((avgGain ?? 0) + gain) / this.length;
      const lossAvg = ((avgLoss ?? 0) + loss) / this.length;
      this.state = [gainAvg, lossAvg, v, nextSeen];
      return rsiFrom(gainAvg, lossAvg);
    }
    const gainAvg = (avgGain! * (this.length - 1) + gain) / this.length;
    const lossAvg = (avgLoss! * (this.length - 1) + loss) / this.length;
    this.state = [gainAvg, lossAvg, v, nextSeen];
    return rsiFrom(gainAvg, lossAvg);
  }
}

class TrueRange extends TaSeries {
  constructor(
    registry: TaRegistry,
    private readonly high: Source,
    private readonly low: Source,
    private readonly close: Source,
  ) {
    super(registry);
  }

  protected override sourceRevision(): number {
    return revisionOf(this.high) + revisionOf(this.low) + revisionOf(this.close);
  }

  protected trueRange(): number {
    const high = value(this.high);
    const low = value(this.low);
    const close = value(this.close);
    const previous = value(this.close, 1);
    // The first bar has no previous close, so it has no true range. This is
    // also where src/lib/indicators.ts starts ATR (index `period`).
    if (![high, low, close, previous].every(Number.isFinite)) return Number.NaN;
    return Math.max(high - low, Math.abs(high - previous), Math.abs(low - previous));
  }

  protected step(): number {
    const tr = this.trueRange();
    if (!Number.isFinite(tr)) return Number.NaN;
    this.state[0] = tr;
    return tr;
  }
}

class Atr extends TrueRange {
  constructor(
    registry: TaRegistry,
    high: Source,
    low: Source,
    close: Source,
    private readonly length: number,
  ) {
    super(registry, high, low, close);
  }

  protected override step(): number {
    const tr = this.trueRange();
    // state: [sum, seen, previous atr]
    const [sum, seen, previous] = this.state;
    if (!Number.isFinite(tr)) return Number.NaN;
    if ((seen ?? 0) < this.length) {
      const nextSum = (sum ?? 0) + tr;
      const nextSeen = (seen ?? 0) + 1;
      const seed = nextSeen === this.length ? nextSum / this.length : Number.NaN;
      this.state = [nextSum, nextSeen, seed];
      return seed;
    }
    const next = (previous! * (this.length - 1) + tr) / this.length;
    this.state = [sum!, seen!, next];
    return next;
  }
}

class Stdev extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    this.state.push(v);
    if (this.state.length > this.length) this.state.shift();
    if (this.state.length < this.length) return Number.NaN;
    const mean = this.state.reduce((sum, item) => sum + item, 0) / this.length;
    const variance =
      this.state.reduce((sum, item) => sum + (item - mean) ** 2, 0) / this.length;
    return Math.sqrt(variance);
  }
}

class Highest extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    this.state.push(v);
    if (this.state.length > this.length) this.state.shift();
    return this.state.length < this.length ? Number.NaN : Math.max(...this.state);
  }
}

class Lowest extends TaSeries {
  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly length: number,
  ) {
    super(registry);
  }

  protected step(): number {
    const v = value(this.source);
    if (!Number.isFinite(v)) return Number.NaN;
    this.state.push(v);
    if (this.state.length > this.length) this.state.shift();
    return this.state.length < this.length ? Number.NaN : Math.min(...this.state);
  }
}

class Change extends TaSeries {
  constructor(
    registry: TaRegistry,
    private readonly source: Source,
    private readonly period: number,
  ) {
    super(registry);
  }

  protected override sourceRevision(): number {
    return revisionOf(this.source);
  }

  protected step(): number {
    return value(this.source) - value(this.source, this.period);
  }
}

class Cross extends TaSeries {
  constructor(
    registry: TaRegistry,
    private readonly a: Source,
    private readonly b: Source,
    private readonly kind: "over" | "under" | "both",
  ) {
    super(registry);
  }

  protected override sourceRevision(): number {
    return revisionOf(this.a) + revisionOf(this.b);
  }

  protected step(): number {
    const [a0, a1, b0, b1] = [value(this.a), value(this.a, 1), value(this.b), value(this.b, 1)];
    if (![a0, a1, b0, b1].every(Number.isFinite)) return 0;
    const over = a1 <= b1 && a0 > b0;
    const under = a1 >= b1 && a0 < b0;
    if (this.kind === "over") return over ? 1 : 0;
    if (this.kind === "under") return under ? 1 : 0;
    return over || under ? 1 : 0;
  }
}

export interface Ta {
  sma(source: Source, length: number): Series;
  ema(source: Source, length: number): Series;
  rma(source: Source, length: number): Series;
  wma(source: Source, length: number): Series;
  rsi(source: Source, length: number): Series;
  atr(high: Source, low: Source, close: Source, length: number): Series;
  tr(high: Source, low: Source, close: Source): Series;
  stdev(source: Source, length: number): Series;
  highest(source: Source, length: number): Series;
  lowest(source: Source, length: number): Series;
  change(source: Source, period?: number): Series;
  crossover(a: Source, b: Source): Series;
  crossunder(a: Source, b: Source): Series;
  cross(a: Source, b: Source): Series;
}

/**
 * The `c.ta` object for one script run. Each call creates a new instance and
 * registers it for the runtime's per-bar advance, so a script never advances
 * anything by hand.
 */
export function createTa(registry: TaRegistry): Ta {
  return {
    sma: (source, length) => new Sma(registry, source, lengthOf(length)).output,
    ema: (source, length) => new Ema(registry, source, lengthOf(length)).output,
    rma: (source, length) => new Ema(registry, source, lengthOf(length), true).output,
    wma: (source, length) => new Wma(registry, source, lengthOf(length)).output,
    rsi: (source, length) => new Rsi(registry, source, lengthOf(length)).output,
    atr: (high, low, close, length) =>
      new Atr(registry, high, low, close, lengthOf(length)).output,
    tr: (high, low, close) => new TrueRange(registry, high, low, close).output,
    stdev: (source, length) => new Stdev(registry, source, lengthOf(length)).output,
    highest: (source, length) => new Highest(registry, source, lengthOf(length)).output,
    lowest: (source, length) => new Lowest(registry, source, lengthOf(length)).output,
    change: (source, period = 1) => new Change(registry, source, lengthOf(period)).output,
    crossover: (a, b) => new Cross(registry, a, b, "over").output,
    crossunder: (a, b) => new Cross(registry, a, b, "under").output,
    cross: (a, b) => new Cross(registry, a, b, "both").output,
  };
}

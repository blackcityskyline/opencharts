/**
 * A read-only view of one numeric series, newest value at `at(0)`.
 *
 * Values are stored oldest → newest, like the chart's candles. Missing bars are
 * `NaN`, never `0`: a zero is a real price and a gap is not (`docs/INDICATOR_SDK.md`).
 * The host and the `ta` functions push and truncate; scripts only read.
 */
export class Series {
  private values: number[];

  constructor(values: readonly number[] = []) {
    this.values = [...values];
  }

  get length(): number {
    return this.values.length;
  }

  /** `at(0)` is the current bar, `at(k)` is `k` bars back; NaN when absent. */
  at(k = 0): number {
    if (!Number.isInteger(k) || k < 0) return Number.NaN;
    const index = this.values.length - 1 - k;
    return index >= 0 && index < this.values.length ? this.values[index]! : Number.NaN;
  }

  /** Lowest finite value over the last `n` bars (default: all), NaN if none. */
  min(n = this.values.length): number {
    let low = Number.POSITIVE_INFINITY;
    for (const value of this.tail(n)) {
      if (Number.isFinite(value) && value < low) low = value;
    }
    return Number.isFinite(low) ? low : Number.NaN;
  }

  /** Highest finite value over the last `n` bars (default: all), NaN if none. */
  max(n = this.values.length): number {
    let high = Number.NEGATIVE_INFINITY;
    for (const value of this.tail(n)) {
      if (Number.isFinite(value) && value > high) high = value;
    }
    return Number.isFinite(high) ? high : Number.NaN;
  }

  /** Runtime and `ta` only: append one bar. */
  push(value: number): void {
    this.values.push(value);
  }

  /** Runtime and `ta` only: drop the provisional tail (rollback). */
  truncate(length: number): void {
    if (length < 0) throw new RangeError("series length must not be negative");
    this.values.length = Math.min(length, this.values.length);
  }

  private tail(n: number): number[] {
    const count = Number.isFinite(n) ? Math.max(0, Math.floor(n)) : 0;
    return count === 0 ? [] : this.values.slice(-count);
  }
}

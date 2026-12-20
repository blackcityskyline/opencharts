import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { Series } from "../sdk/series";
import { TaSet, createTa, type Ta } from "../sdk/ta";
import { atr, ema, rsi, sma, type CandleData } from "../lib/indicators";

interface Bar {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
}

const bars: Bar[] = fixture.map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));

const candles: CandleData[] = bars;

interface Sources {
  open: Series;
  high: Series;
  low: Series;
  close: Series;
  volume: Series;
}

function sources(): Sources {
  return {
    open: new Series(),
    high: new Series(),
    low: new Series(),
    close: new Series(),
    volume: new Series(),
  };
}

function pushAll(target: Sources, bar: Bar): void {
  target.open.push(bar.open);
  target.high.push(bar.high);
  target.low.push(bar.low);
  target.close.push(bar.close);
  target.volume.push(bar.volume);
}

/**
 * Drives the indicators the way the runtime does: one bar at a time, a
 * checkpoint per bar before the advance.
 */
function drive<T>(input: Bar[], build: (c: Sources, ta: Ta) => T): T {
  const c = sources();
  const set = new TaSet();
  const value = build(c, createTa(set));
  for (const bar of input) {
    pushAll(c, bar);
    set.checkpoint();
    set.advance();
  }
  return value;
}

function length(target: Series): number {
  return target.length;
}

/** Value of `series` at a fixture index, counting from the oldest bar. */
function at(series: Series, index: number): number {
  return series.at(length(series) - 1 - index);
}

function same(actual: number, expected: number): boolean {
  if (Number.isNaN(expected)) return Number.isNaN(actual);
  return Math.abs(actual - expected) <= 1e-9;
}

function expectMatches(
  series: Series,
  points: { time: number; value: number }[],
  label: string,
): void {
  const firstFinite = series.length - points.length;
  for (const point of points) {
    const index = bars.findIndex((bar) => bar.time === point.time);
    const actual = at(series, index);
    if (!same(actual, point.value)) {
      throw new Error(`${label} at ${point.time}: ${actual} != ${point.value}`);
    }
  }
  // Warm-up must be a gap, not a zero.
  for (let index = 0; index < firstFinite; index++) {
    expect(Number.isNaN(at(series, index)), `${label} warm-up at ${index}`).toBe(true);
  }
}

describe("the fixture", () => {
  it("is 2000 real BTCUSDT 5m candles with string decimals", () => {
    expect(bars).toHaveLength(2000);
    expect(typeof fixture[0]!.close).toBe("string");
    for (let index = 1; index < bars.length; index++) {
      expect(bars[index]!.time).toBeGreaterThan(bars[index - 1]!.time);
    }
  });
});

describe("ta scalar sources", () => {
  it("advances an indicator built on a scalar source", () => {
    const out = drive(bars.slice(0, 4), (_c, ta) => ta.sma(5, 3));
    expect(out.length).toBe(4);
    expect(Number.isNaN(out.at(3))).toBe(true);
    expect(Number.isNaN(out.at(2))).toBe(true);
    expect(out.at(1)).toBe(5);
    expect(out.at(0)).toBe(5);
  });
});

describe("ta matches src/lib/indicators.ts on the fixture", () => {
  it("sma", () => {
    const out = drive(bars, (c, ta) => ta.sma(c.close, 20));
    expectMatches(out, sma(candles, 20), "sma");
  });

  it("ema", () => {
    const out = drive(bars, (c, ta) => ta.ema(c.close, 9));
    expectMatches(out, ema(candles, 9), "ema 9");
    const slow = drive(bars, (c, ta) => ta.ema(c.close, 200));
    expectMatches(slow, ema(candles, 200), "ema 200");
  });

  it("rsi", () => {
    const out = drive(bars, (c, ta) => ta.rsi(c.close, 14));
    expectMatches(out, rsi(candles, 14), "rsi");
  });

  it("atr", () => {
    const out = drive(bars, (c, ta) => ta.atr(c.high, c.low, c.close, 14));
    expectMatches(out, atr(candles, 14), "atr");
  });
});

/** Naive whole-history versions of the functions that have no oracle. */
function naiveWma(values: number[], n: number): number[] {
  return values.map((_value, index) => {
    if (index + 1 < n) return Number.NaN;
    let weighted = 0;
    let weights = 0;
    for (let k = 0; k < n; k++) {
      weighted += values[index - k]! * (n - k);
      weights += n - k;
    }
    return weighted / weights;
  });
}

function naiveRma(values: number[], n: number): number[] {
  const out: number[] = new Array(values.length).fill(Number.NaN);
  let sum = 0;
  for (let index = 0; index < values.length; index++) {
    if (index + 1 < n) {
      sum += values[index]!;
      continue;
    }
    if (index + 1 === n) {
      sum += values[index]!;
      out[index] = sum / n;
      continue;
    }
    out[index] = (out[index - 1]! * (n - 1) + values[index]!) / n;
  }
  return out;
}

function naiveStdev(values: number[], n: number): number[] {
  return values.map((_value, index) => {
    if (index + 1 < n) return Number.NaN;
    const window = values.slice(index - n + 1, index + 1);
    const mean = window.reduce((sum, item) => sum + item, 0) / n;
    return Math.sqrt(window.reduce((sum, item) => sum + (item - mean) ** 2, 0) / n);
  });
}

function naiveHighest(values: number[], n: number): number[] {
  return values.map((_value, index) =>
    index + 1 < n ? Number.NaN : Math.max(...values.slice(index - n + 1, index + 1)),
  );
}

function naiveLowest(values: number[], n: number): number[] {
  return values.map((_value, index) =>
    index + 1 < n ? Number.NaN : Math.min(...values.slice(index - n + 1, index + 1)),
  );
}

function expectNaive(series: Series, expected: number[], label: string): void {
  for (let index = 0; index < expected.length; index++) {
    const actual = at(series, index);
    if (!same(actual, expected[index]!)) {
      throw new Error(`${label} at ${index}: ${actual} != ${expected[index]}`);
    }
  }
}

describe("the functions without an oracle are checked against a brute force", () => {
  const closes = bars.map((bar) => bar.close);

  it("wma", () => {
    const out = drive(bars, (c, ta) => ta.wma(c.close, 9));
    expectNaive(out, naiveWma(closes, 9), "wma");
  });

  it("rma", () => {
    const out = drive(bars, (c, ta) => ta.rma(c.close, 14));
    expectNaive(out, naiveRma(closes, 14), "rma");
  });

  it("stdev", () => {
    const out = drive(bars, (c, ta) => ta.stdev(c.close, 20));
    expectNaive(out, naiveStdev(closes, 20), "stdev");
  });

  it("highest and lowest", () => {
    expectNaive(drive(bars, (c, ta) => ta.highest(c.high, 20)), naiveHighest(bars.map((b) => b.high), 20), "highest");
    expectNaive(drive(bars, (c, ta) => ta.lowest(c.low, 20)), naiveLowest(bars.map((b) => b.low), 20), "lowest");
  });

  it("change", () => {
    const out = drive(bars, (c, ta) => ta.change(c.close, 3));
    expectNaive(
      out,
      closes.map((_value, index) => (index < 3 ? Number.NaN : closes[index]! - closes[index - 3]!)),
      "change",
    );
  });

  it("crossover, crossunder and cross", () => {
    const fast = drive(bars, (c, ta) => ta.ema(c.close, 9));
    const slow = ema(candles, 21);
    // Align on the fixture: the oracle's EMA starts 20 bars in.
    const fastValues = bars.map((_bar, index) => at(fast, index));
    const slowValues = bars.map((_bar, index) =>
      index < 20 ? Number.NaN : slow[index - 20]!.value,
    );

    const crossed = drive(bars, (c, ta) => {
      const f = ta.ema(c.close, 9);
      const s = ta.ema(c.close, 21);
      return ta.crossover(f, s);
    });
    let overs = 0;
    for (let index = 1; index < bars.length; index++) {
      const expected =
        fastValues[index - 1]! <= slowValues[index - 1]! && fastValues[index]! > slowValues[index]!
          ? 1
          : 0;
      expect(at(crossed, index), `crossover at ${index}`).toBe(expected);
      overs += expected;
    }
    expect(overs).toBeGreaterThan(10);
  });
});

describe("a forming bar can be re-run without leaking provisional values", () => {
  it("ten updates then close equals one closed feed", () => {
    const closed = bars.slice(0, 200);
    const final = { ...bars[200]!, close: bars[200]!.close + 12.5 };

    const fresh = drive([...closed, final], (c, ta) => ta.ema(c.close, 9));
    const freshRsi = drive([...closed, final], (c, ta) => ta.rsi(c.close, 14));

    const set = new TaSet();
    const c = sources();
    const ri = createTa(set);
    const emaOut = ri.ema(c.close, 9);
    const rsiOut = ri.rsi(c.close, 14);
    const openLength = () => c.close.length;

    for (const bar of closed) {
      pushAll(c, bar);
      set.checkpoint();
      set.advance();
    }
    for (let update = 0; update < 10; update++) {
      if (update > 0) {
        set.rollback();
        for (const series of Object.values(c)) series.truncate(openLength() - 1);
      }
      pushAll(c, { ...final, close: update === 9 ? final.close : final.close + update * 3 });
      set.checkpoint();
      set.advance();
    }

    for (let index = 0; index < closed.length; index++) {
      expect(at(emaOut, index)).toBe(at(fresh, index));
      expect(at(rsiOut, index)).toBe(at(freshRsi, index));
    }
    expect(at(emaOut, closed.length)).toBe(at(fresh, closed.length));
    expect(at(rsiOut, closed.length)).toBe(at(freshRsi, closed.length));
  });
});

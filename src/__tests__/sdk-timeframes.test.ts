import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { Runner, type Candle, type ScriptDeclaration } from "../sdk/runtime";
import { ema } from "../lib/indicators";

const bars: Candle[] = fixture.map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));
const HOUR = 3600;
const FIVE = 300;

interface Bucket extends Candle {
  time: number;
}

function hourly(input: Candle[]): Bucket[] {
  const buckets = new Map<number, Bucket>();
  for (const bar of input) {
    const start = Math.floor(bar.time / HOUR) * HOUR;
    const bucket = buckets.get(start);
    if (bucket) {
      bucket.high = Math.max(bucket.high, bar.high);
      bucket.low = Math.min(bucket.low, bar.low);
      bucket.close = bar.close;
      bucket.volume = (bucket.volume ?? 0) + (bar.volume ?? 0);
    } else {
      buckets.set(start, { ...bar, time: start });
    }
  }
  return [...buckets.values()].sort((a, b) => a.time - b.time);
}

function script(forming: boolean): ScriptDeclaration {
  return {
    id: `test.h1.${forming}`,
    name: "H1 close",
    plots: { h1: {}, ema: {} },
    setup(c) {
      const h1 = c.request("1h", { forming });
      return { h1, ema: c.ta!.ema(h1.close, 9) };
    },
    bar(c, state) {
      const h1 = state.h1 as { close: { at(k?: number): number } };
      const emaLine = state.ema as { at(k?: number): number };
      c.plot("h1", h1.close.at(0));
      c.plot("ema", emaLine.at(0));
    },
  };
}

const htfs = hourly(bars);
const bt = hourly(bars);

/** The last hourly bar that had closed by the close of 5m bar `index`. */
function expectedIndex(index: number): number {
  const closeTime = bars[index]!.time + FIVE;
  let found = -1;
  for (let h = 0; h < bt.length; h++) {
    if (bt[h]!.time + HOUR <= closeTime) found = h;
    else break;
  }
  return found;
}

describe("higher timeframes", () => {
  it("returns the last CLOSED 1h bar at every 5m bar, never the future", () => {
    const result = new Runner(script(false), { timeframe: "5m" }).run(bars);
    const h1 = result.plots.h1 ?? [];
    const line = result.plots.ema ?? [];
    expect(h1).toHaveLength(bars.length - 4); // the 21:00 hour closes at 22:00
    const emaByTime = new Map(ema(bt, 9).map((point) => [point.time, point.value]));

    for (const point of h1) {
      const index = bars.findIndex((bar) => bar.time === point.time);
      const expected = bt[expectedIndex(index)]!;
      expect(point.value, `h1 close at ${point.time}`).toBe(expected.close);
      // No lookahead: that bar's close time is never after this bar's close.
      expect(expected.time + HOUR).toBeLessThanOrEqual(bars[index]!.time + FIVE);
    }
    let compared = 0;
    for (const point of line) {
      const index = bars.findIndex((bar) => bar.time === point.time);
      const expected = bt[expectedIndex(index)]!;
      const oracle = emaByTime.get(expected.time);
      if (oracle === undefined) continue; // 1h EMA warm-up
      expect(point.value, `h1 ema at ${point.time}`).toBeCloseTo(oracle, 9);
      compared++;
    }
    expect(compared).toBeGreaterThan(1000);
    void htfs;
  });

  it("with forming:true the current hour repaints and is not the closed value", () => {
    // A bar three 5m bars into its hour: the 1h bucket is still open.
    const index = bars.findIndex((bar, at) => at > 300 && bar.time % HOUR === FIVE * 2);
    const input = bars.slice(0, index + 1);
    const openHour = new Runner(script(false), { timeframe: "5m", live: true }).run(input, true);
    const liveHour = new Runner(script(true), { timeframe: "5m", live: true }).run(input, true);

    const closedValue = openHour.plots.h1?.at(-1)?.value;
    const liveValue = liveHour.plots.h1?.at(-1)?.value;
    expect(liveValue).not.toBe(closedValue);
    expect(liveValue).toBe(bars[index]!.close);
    // The closed request keeps showing the last completed hour.
    expect(closedValue).toBe(bt[expectedIndex(index)]!.close);
  });
});

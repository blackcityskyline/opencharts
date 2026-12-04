import { describe, expect, it } from "vitest";
import { resampleCandles, sliceBarsToCursor } from "../pages/trading/replay-resample.ts";
import { findIndicator } from "../lib/indicator-plugins/registry.ts";

const bar = (time: number, open: number, high: number, low: number, close: number, volume = 1) => ({
  time,
  open,
  high,
  low,
  close,
  volume,
});

describe("replay resample", () => {
  it("keeps 1m bars but normalises milliseconds to seconds", () => {
    const out = resampleCandles(
      [bar(1_700_000_040_000, 1, 2, 0, 1.5), bar(1_700_000_100_000, 1.5, 2.5, 1, 2)],
      "1m",
    );
    expect(out.map((c) => c.time)).toEqual([1_700_000_040, 1_700_000_100]);
    expect(out[1]?.close).toBe(2);
  });

  it("aggregates OHLC and volume into the chosen interval", () => {
    // Align the fixture to a 15m boundary so bucket membership is unambiguous.
    const base = Math.floor(1_700_000_000 / 900) * 900 * 1000;
    const out = resampleCandles(
      [
        bar(base, 100, 105, 99, 102, 2),
        bar(base + 60_000, 102, 110, 101, 108, 3),
        bar(base + 120_000, 108, 109, 100, 101, 4),
        bar(base + 900_000, 101, 103, 100, 102, 5),
      ],
      "15m",
    );
    expect(out).toHaveLength(2);
    expect(out[0]).toMatchObject({
      time: base / 1000,
      open: 100,
      high: 110,
      low: 99,
      close: 101,
      volume: 9,
    });
    expect(out[1]).toMatchObject({ open: 101, close: 102, volume: 5 });
  });

  it("never feeds an indicator a bar after the cursor", () => {
    const start = Math.floor(1_700_000_000 / 60) * 60 * 1000;
    const bars = Array.from({ length: 40 }, (_, i) => ({
      t: start + i * 60_000,
      o: 100 + i,
      h: 101 + i,
      l: 99 + i,
      c: 100.5 + i,
      v: 1,
    }));
    const cut = bars[24]!.t;
    const candles = resampleCandles(sliceBarsToCursor(bars, cut), "1m");
    expect(candles.at(-1)!.time).toBeLessThanOrEqual(cut / 1000);

    const ema = findIndicator("EMA")!;
    const output = ema.compute(candles, {}, { isDark: true, colors: { up: "#0f0", down: "#f00" } });
    const times = output.series?.flatMap((series) => series.points.map((point) => point.time)) ?? [];
    expect(times.length).toBeGreaterThan(0);
    for (const time of times) expect(time).toBeLessThanOrEqual(cut / 1000);
  });
});

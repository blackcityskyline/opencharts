import { describe, expect, it } from "vitest";
import { REPLAY_STEP_SECONDS, replayCandles } from "../pages/trading/replay-chart.ts";
import { findIndicator } from "../lib/indicator-plugins/registry.ts";

const start = Math.floor(1_700_000_000 / 3600) * 3600;
const minute = (i: number, price = 100 + i) => ({
  t: (start + i * 60) * 1000,
  o: price,
  h: price + 1,
  l: price - 1,
  c: price + 0.5,
  v: 1,
});

describe("replay candles", () => {
  it("builds the chart from the session's one-minute steps", () => {
    expect(REPLAY_STEP_SECONDS).toBe(60);
    const candles = replayCandles([minute(0), minute(1)], minute(1).t, "1m");
    expect(candles.map((c) => c.time)).toEqual([start, start + 60]);
    expect(candles[1]!.close).toBeCloseTo(101.5, 9);
  });

  it("aggregates the steps into the chart timeframe", () => {
    const buffer = Array.from({ length: 4 }, (_, i) => minute(i));
    const candles = replayCandles(buffer, buffer[3]!.t, "5m");
    expect(candles).toHaveLength(1);
    expect(candles[0]).toMatchObject({
      time: start,
      open: 100,
      high: 104,
      low: 99,
      close: 103.5,
      volume: 4,
    });
  });

  it("a five-minute bar closes on the fifth forward step", () => {
    const buffer = Array.from({ length: 12 }, (_, i) => minute(i));
    for (let step = 1; step <= 5; step += 1) {
      const candles = replayCandles(buffer, buffer[step - 1]!.t, "5m");
      expect(candles, `step ${step}`).toHaveLength(1);
    }
    expect(replayCandles(buffer, buffer[4]!.t, "5m")).toHaveLength(1);
    // The sixth minute lands in the next bucket: the first bar is now closed
    // and only the aggregate up to the cursor is visible.
    const after = replayCandles(buffer, buffer[5]!.t, "5m");
    expect(after.map((c) => c.time)).toEqual([start, start + 300]);
  });

  it("buckets a custom interval from the period, not a fallback", () => {
    // 7m is not in the millisecond table: a fallback to 1m would keep two bars
    // where 6m of steps belong to one 7m bucket.
    const base = 42_000;
    const bars = [
      { t: base * 1000, o: 1, h: 2, l: 0, c: 1, v: 1 },
      { t: (base + 420) * 1000, o: 1, h: 2, l: 0, c: 2, v: 1 },
    ];
    expect(replayCandles(bars, bars[1]!.t, "7m").map((c) => c.time)).toEqual([
      base,
      base + 420,
    ]);
    const merged = replayCandles(
      [bars[0]!, { ...bars[1]!, t: (base + 360) * 1000 }],
      (base + 360) * 1000,
      "7m",
    );
    expect(merged).toHaveLength(1);
    expect(merged[0]!.close).toBe(2);
  });

  it("never feeds an indicator a bar after the cursor", () => {
    const buffer = Array.from({ length: 40 }, (_, i) => minute(i));
    const cut = buffer[24]!.t;
    const candles = replayCandles(buffer, cut, "1m");
    expect(candles.at(-1)!.time).toBeLessThanOrEqual(cut / 1000);

    const ema = findIndicator("EMA")!;
    const output = ema.compute(candles, {}, { isDark: true, colors: { up: "#0f0", down: "#f00" } });
    const times = output.series?.flatMap((series) => series.points.map((point) => point.time)) ?? [];
    expect(times.length).toBeGreaterThan(0);
    for (const time of times) expect(time).toBeLessThanOrEqual(cut / 1000);
  });

  it("an empty buffer or a cursor before it yields nothing", () => {
    expect(replayCandles([], null, "5m")).toEqual([]);
    expect(replayCandles([minute(0)], minute(0).t - 60_000, "5m")).toEqual([]);
  });

  it("skips a malformed step instead of blanking the session", () => {
    const buffer = [minute(0), { ...minute(1), c: Number.NaN }, minute(2)];
    const candles = replayCandles(buffer, buffer[2]!.t, "1m");
    expect(candles.map((c) => c.time)).toEqual([start, start + 120]);
  });
});

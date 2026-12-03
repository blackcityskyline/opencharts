import { describe, expect, it } from "vitest";
import { ema, rsi, sma } from "../lib/indicators.ts";
import type { CandleData } from "../lib/indicators.ts";
import { INDICATOR_PLUGINS, INDICATOR_REGISTRY, findIndicator } from "../lib/indicator-plugins/registry.ts";
import { detectFractals } from "../lib/indicator-plugins/trading-tools.ts";
import type { IndicatorContext } from "../lib/indicator-plugins/types.ts";

const ctx: IndicatorContext = {
  isDark: true,
  colors: { up: "#0ecb81", down: "#f6465d" },
};

/** Deterministic random walk tall enough for every default period. */
function walk(n = 400): CandleData[] {
  const out: CandleData[] = [];
  let seed = 42;
  const rnd = () => {
    seed = (seed * 1103515245 + 12345) % 2 ** 31;
    return seed / 2 ** 31;
  };
  let close = 100;
  for (let i = 0; i < n; i++) {
    const open = close;
    close = Math.max(1, open + (rnd() - 0.5) * 2);
    const high = Math.max(open, close) + rnd();
    const low = Math.min(open, close) - rnd();
    out.push({ time: 1_700_000_000 + i * 60, open, high, low, close, volume: 1 + i });
  }
  return out;
}

/** Candles from explicit highs/lows — used to pin pivot detection. */
function fromSeries(points: { high: number; low: number }[]): CandleData[] {
  return points.map((p, i) => ({
    time: 1_700_000_000 + i * 60,
    open: (p.high + p.low) / 2,
    high: p.high,
    low: p.low,
    close: (p.high + p.low) / 2,
  }));
}

describe("indicator plugin registry", () => {
  it("has unique ids", () => {
    const ids = INDICATOR_REGISTRY.map((r) => r.type);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("exposes every plugin to the toolbar", () => {
    expect(INDICATOR_REGISTRY).toHaveLength(INDICATOR_PLUGINS.length);
    expect(findIndicator("TT_FRACTALS")?.label).toContain("Fractals");
  });

  it.each(INDICATOR_PLUGINS.map((p) => p.id))("%s computes finite, ordered series", (id) => {
    const plugin = findIndicator(id)!;
    const output = plugin.compute(walk(), plugin.defaultParams, ctx);

    const points = (output.series ?? []).flatMap((s) => s.points);
    for (const p of points) {
      expect(Number.isFinite(p.time)).toBe(true);
      expect(Number.isFinite(p.value)).toBe(true);
    }
    for (const scenario of output.series ?? []) {
      const times = scenario.points.map((p) => p.time);
      expect(times).toEqual([...times].sort((a, b) => a - b));
    }
    for (const marker of output.markers ?? []) {
      expect(Number.isFinite(marker.time)).toBe(true);
      expect(["aboveBar", "belowBar"]).toContain(marker.position);
    }
  });
});

describe("ports keep the original maths", () => {
  it("EMA plugin matches the reference EMA", () => {
    const candles = walk(120);
    const plugin = findIndicator("EMA")!;
    const series = plugin.compute(candles, plugin.defaultParams, ctx).series![0]!;
    expect(series.points).toEqual(ema(candles, 20));
  });

  it("TT EMA set uses ohlc4 and the Pine defaults (only the first line)", () => {
    const candles = walk(300);
    const plugin = findIndicator("TT_EMA")!;
    const series = plugin.compute(candles, plugin.defaultParams, ctx).series!;
    expect(series).toHaveLength(1);
    expect(series[0]!.key).toBe("ema1");
    expect(series[0]!.points).toHaveLength(candles.length - 19);

    // First value is the mean of the first 20 ohlc4 prices, not of the closes.
    const ohlc4 = candles.map((c) => (c.open + c.high + c.low + c.close) / 4);
    const seed = ohlc4.slice(0, 20).reduce((a, b) => a + b, 0) / 20;
    expect(series[0]!.points[0]!.value).toBeCloseTo(seed, 10);
  });

  it("Keltner brackets its basis symmetrically", () => {
    const candles = walk(200);
    const plugin = findIndicator("TT_KC")!;
    const [upper, basis, lower] = plugin.compute(candles, plugin.defaultParams, ctx).series!;
    expect(basis!.points.length).toBeGreaterThan(0);
    for (let i = 0; i < basis!.points.length; i++) {
      const b = basis!.points[i]!.value;
      expect(upper!.points[i]!.value).toBeGreaterThan(b);
      expect(lower!.points[i]!.value).toBeLessThan(b);
    }
  });
});

describe("fractals: detection and ST -> IT -> LT promotion", () => {
  // Highs with three peaks: 10, 12, 11. A 1-bar span (3-bar fractal) makes each
  // one a pivot; once the third lands, the middle peak is the local extreme of
  // the last three, so it must be promoted to intermediate term.
  const points = [
    { high: 5, low: 4 },
    { high: 8, low: 6 },
    { high: 10, low: 7 }, // peak 1
    { high: 8, low: 6 },
    { high: 9, low: 7 },
    { high: 12, low: 9 }, // peak 2 — the promoted one
    { high: 9, low: 7 },
    { high: 8, low: 6 },
    { high: 11, low: 7 }, // peak 3
    { high: 8, low: 6 },
    { high: 6, low: 4 },
    { high: 5, low: 3 },
  ];

  it("finds each pivot one bar after its confirmation", () => {
    const levels = detectFractals(fromSeries(points), 2, 3);
    const highs = levels.shortTerm.filter((p) => p.isHigh).map((p) => p.price);
    expect(highs).toEqual([10, 12, 11]);
  });

  it("promotes the middle of three swings into the next tier", () => {
    const levels = detectFractals(fromSeries(points), 2, 3);
    expect(levels.intermediate.map((p) => p.price)).toEqual([12]);
    // Three intermediate swings would be needed before a long-term one exists.
    expect(levels.longTerm).toEqual([]);
  });

  it("renders arrows only for the tiers the defaults enable", () => {
    const plugin = findIndicator("TT_FRACTALS")!;
    const markers = plugin.compute(fromSeries(points), plugin.defaultParams, ctx).markers!;
    expect(markers.map((m) => m.color)).toEqual(["#ffa500"]);
    expect(markers[0]!.position).toBe("aboveBar");
  });
});

describe("tt2 ports", () => {
  it("3/10 oscillator is the spread of the two SMAs with a zero level", () => {
    const candles = walk(120);
    const plugin = findIndicator("TT_310")!;
    const out = plugin.compute(candles, plugin.defaultParams, ctx);

    const fast = new Map(sma(candles, 3).map((p) => [p.time, p.value]));
    const slow = new Map(sma(candles, 10).map((p) => [p.time, p.value]));
    const line = out.series!.find((s) => s.key === "line")!;
    for (const point of line.points) {
      expect(point.value).toBeCloseTo(fast.get(point.time)! - slow.get(point.time)!, 10);
    }
    expect(out.levels).toEqual([{ price: 0, color: "#888", lineStyle: "solid" }]);
  });

  it("RSI + divergence plots the reference RSI and keeps markers on real bars", () => {
    const candles = walk(300);
    const plugin = findIndicator("TT_RSI_DIV")!;
    const out = plugin.compute(candles, plugin.defaultParams, ctx);

    const rsiSeries = out.series!.find((s) => s.key === "rsi")!;
    expect(rsiSeries.points).toEqual(rsi(candles, 14));

    const times = new Set(candles.map((c) => c.time));
    for (const marker of out.markers ?? []) {
      expect(times.has(marker.time)).toBe(true);
      expect(["aboveBar", "belowBar"]).toContain(marker.position);
    }
  });

  it("draws no divergence markers when both toggles are off", () => {
    const plugin = findIndicator("TT_RSI_DIV")!;
    const out = plugin.compute(walk(300), { ...plugin.defaultParams, showRegular: 0, showHidden: 0 }, ctx);
    expect(out.markers ?? []).toEqual([]);
  });
});

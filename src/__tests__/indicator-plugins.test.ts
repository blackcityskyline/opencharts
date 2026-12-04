import { describe, expect, it } from "vitest";
import { ema, rsi, sma } from "../lib/indicators.ts";
import type { CandleData } from "../lib/indicators.ts";
import { INDICATOR_PLUGINS, INDICATOR_REGISTRY, findIndicator } from "../lib/indicator-plugins/registry.ts";
import { detectFractals } from "../lib/indicator-plugins/trading-tools.ts";
import {
  createInstance,
  removeInstance,
  sanitizeInstance,
  sanitizeInstances,
  serializeInstances,
  toggleInstance,
  updateInstanceParams,
} from "../lib/indicator-plugins/instances.ts";
import { defaultsFor, type IndicatorContext } from "../lib/indicator-plugins/types.ts";
import { styleKey } from "../lib/indicator-plugins/style.ts";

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
    const output = plugin.compute(walk(), defaultsFor(plugin), ctx);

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
    const series = plugin.compute(candles, defaultsFor(plugin), ctx).series![0]!;
    expect(series.points).toEqual(ema(candles, 20));
  });

  it("TT EMA set uses ohlc4 and the Pine defaults (only the first line)", () => {
    const candles = walk(300);
    const plugin = findIndicator("TT_EMA")!;
    const series = plugin.compute(candles, defaultsFor(plugin), ctx).series!;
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
    const [upper, basis, lower] = plugin.compute(candles, defaultsFor(plugin), ctx).series!;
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
    const markers = plugin.compute(fromSeries(points), defaultsFor(plugin), ctx).markers!;
    expect(markers.map((m) => m.color)).toEqual(["#ffa500"]);
    expect(markers[0]!.position).toBe("aboveBar");
  });
});

describe("tt2 ports", () => {
  it("3/10 oscillator is the spread of the two SMAs with a zero level", () => {
    const candles = walk(120);
    const plugin = findIndicator("TT_310")!;
    const out = plugin.compute(candles, defaultsFor(plugin), ctx);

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
    const out = plugin.compute(candles, defaultsFor(plugin), ctx);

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
    const out = plugin.compute(walk(300), { ...defaultsFor(plugin), showRegular: 0, showHidden: 0 }, ctx);
    expect(out.markers ?? []).toEqual([]);
  });
});

describe("indicator settings", () => {
  it.each(INDICATOR_PLUGINS.map((p) => p.id))("%s describes every parameter", (id) => {
    const plugin = findIndicator(id)!;
    const defaults = defaultsFor(plugin);
    expect(Object.keys(defaults).sort()).toEqual(plugin.params.map((p) => p.key).sort());

    for (const spec of plugin.params) {
      expect(Number.isFinite(spec.default)).toBe(true);
      if (spec.kind === "select") {
        expect(spec.options?.some((o) => o.value === spec.default)).toBe(true);
      }
      if (spec.min !== undefined) expect(spec.default).toBeGreaterThanOrEqual(spec.min);
      if (spec.max !== undefined) expect(spec.default).toBeLessThanOrEqual(spec.max);
    }
  });

  it("gives the registry the same defaults as the plugin", () => {
    for (const config of INDICATOR_REGISTRY) {
      expect(config.defaultParams).toEqual(defaultsFor(findIndicator(config.type)!));
    }
  });
});

describe("indicator style", () => {
  it.each(INDICATOR_PLUGINS.map((p) => p.id))("%s paints every series it draws", (id) => {
    const plugin = findIndicator(id)!;
    const specs = plugin.style ?? [];
    // One uniform system: every indicator offers paint controls.
    expect(specs.length).toBeGreaterThan(0);

    const keys = specs.map(styleKey);
    expect(new Set(keys).size).toBe(keys.length);
    for (const spec of specs) {
      expect(spec.label.length).toBeGreaterThan(0);
      if (spec.kind === "color") expect(String(spec.default)).toMatch(/^#[0-9a-f]{6,8}$/i);
      if (spec.kind === "width") expect([1, 2, 3, 4]).toContain(Number(spec.default));
      if (spec.kind === "lineStyle") {
        expect(["solid", "dotted", "dashed"]).toContain(String(spec.default));
      }
      if (spec.target === "series") expect(spec.series).toBeTruthy();
    }

    // Every series the default settings draw has a colour control, so a new
    // plot cannot ship without a Style entry.
    const painted = new Set(
      specs.filter((spec) => spec.target === "series").map((spec) => spec.series),
    );
    const out = plugin.compute(walk(300), defaultsFor(plugin), ctx);
    for (const series of out.series ?? []) expect(painted.has(series.key)).toBe(true);
  });
});

describe("indicator instances", () => {
  it("gives every instance a distinct id on plain-HTTP hosting", () => {
    const real = globalThis.crypto.randomUUID;
    // LAN hosting is not a secure context, so randomUUID is absent there.
    globalThis.crypto.randomUUID = undefined as unknown as typeof real;
    try {
      const ids = new Set(
        Array.from({ length: 50 }, () => createInstance("EMA")!.uid),
      );
      expect(ids.size).toBe(50);
    } finally {
      globalThis.crypto.randomUUID = real;
    }
  });

  it("creates an instance with the plugin defaults", () => {
    const instance = createInstance("TT_KC")!;
    expect(instance.type).toBe("TT_KC");
    expect(instance.params).toEqual(defaultsFor(findIndicator("TT_KC")!));
    expect(instance.uid).toBeTruthy();
  });

  it("toggles one instance per type", () => {
    const added = toggleInstance([], "EMA");
    expect(added).toHaveLength(1);
    expect(toggleInstance(added, "EMA")).toEqual([]);
  });

  it("keeps two instances of the same plugin independent", () => {
    const a = createInstance("EMA")!;
    const b = createInstance("EMA")!;
    const list = updateInstanceParams([a, b], a.uid, { period: 50 });
    expect(list.find((i) => i.uid === a.uid)!.params.period).toBe(50);
    expect(list.find((i) => i.uid === b.uid)!.params.period).toBe(20);
    expect(removeInstance(list, a.uid)).toHaveLength(1);
  });

  it("merges saved params over the defaults and drops unknown keys", () => {
    const instance = sanitizeInstance({
      type: "EMA",
      params: { period: 99, bogus: 1, other: "x" },
    })!;
    expect(instance.params).toEqual({ period: 99 });
  });

  it("falls back to defaults when a saved value is not a number", () => {
    const instance = sanitizeInstance({ type: "EMA", params: { period: "99" } })!;
    expect(instance.params.period).toBe(20);
  });

  it("drops instances whose plugin no longer exists, and reads legacy type lists", () => {
    const list = sanitizeInstances(["EMA", "GONE", { type: "RSI", params: { period: 7 } }]);
    expect(list.map((i) => i.type)).toEqual(["EMA", "RSI"]);
    expect(list[1]!.params.period).toBe(7);
  });

  it("keeps an explicit pane side and survives a round trip", () => {
    const above = sanitizeInstance({ type: "TT_310", pane: "above" })!;
    expect(above.pane).toBe("above");
    // An overlay can be moved into a panel, so its side is kept too.
    expect(sanitizeInstance({ type: "EMA", pane: "above" })!.pane).toBe("above");
    // Garbage falls back to the side the plugin declares.
    expect(sanitizeInstance({ type: "TT_310", pane: "sideways" })!.pane).toBe("below");
    expect(serializeInstances([above])[0]!.pane).toBe("above");
  });

  it("survives garbage instead of throwing", () => {
    expect(sanitizeInstances(null)).toEqual([]);
    expect(sanitizeInstances([null, 42, {}, "NOPE"])).toEqual([]);
  });
});

describe("volume indicator", () => {
  it("is a pane indicator with configurable settings", () => {
    const config = INDICATOR_REGISTRY.find((entry) => entry.type === "VOL");
    expect(config?.pane).toBe("below");
    expect(config?.params.map((param) => param.key)).toContain("ma");
  });

  it("splits volume into rising and falling histograms", () => {
    const plugin = findIndicator("VOL")!;
    const candles: CandleData[] = [
      { time: 1, open: 10, high: 11, low: 9, close: 11, volume: 5 },
      { time: 2, open: 11, high: 12, low: 9, close: 10, volume: 7 },
      { time: 3, open: 10, high: 11, low: 9, close: 11, volume: 0 },
    ];
    const output = plugin.compute(candles, { ma: 0 }, ctx);
    const up = output.series?.find((series) => series.key === "up");
    const down = output.series?.find((series) => series.key === "down");
    expect(up?.points).toEqual([{ time: 1, value: 5 }]);
    expect(down?.points).toEqual([{ time: 2, value: 7 }]);
    // Zero-volume bars are gaps, not zero-height bars.
    expect(up?.points).toHaveLength(1);
  });

  it("adds a moving average when the period is set", () => {
    const plugin = findIndicator("VOL")!;
    const candles: CandleData[] = [1, 2, 3].map((value, i) => ({
      time: i,
      open: 1,
      high: 1,
      low: 1,
      close: 1,
      volume: value,
    }));
    const output = plugin.compute(candles, { ma: 2 }, ctx);
    const ma = output.series?.find((series) => series.key === "ma");
    expect(ma?.points).toEqual([
      { time: 1, value: 1.5 },
      { time: 2, value: 2.5 },
    ]);
  });
});

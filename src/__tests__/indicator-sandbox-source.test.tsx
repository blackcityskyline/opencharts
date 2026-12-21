import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { builtinSeedSource } from "../lib/indicator-plugins/builtin-sources.ts";
import { INDICATOR_PLUGINS, findIndicator } from "../lib/indicator-plugins/registry.ts";
import { defaultsFor, type IndicatorContext } from "../lib/indicator-plugins/types.ts";
import { handleRun } from "../sdk/host/worker.ts";
import type { Candle } from "../sdk/runtime.ts";

const candles: Candle[] = fixture.slice(0, 400).map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));

describe("built-in source seeds", () => {
  it.each(INDICATOR_PLUGINS.map((plugin) => plugin.id))(
    "%s seeds an SDK script that runs in the sandbox",
    (id) => {
      const plugin = INDICATOR_PLUGINS.find((item) => item.id === id)!;
      const source = builtinSeedSource(plugin);
      expect(source).toContain("indicator({");
      const reply = handleRun({
        type: "run",
        id: 1,
        source,
        candles,
        options: { inputs: defaultsFor(plugin), timeframe: "5m" },
      });
      expect(reply.error).toBeUndefined();
      expect(reply.result?.error).toBeUndefined();
      expect(reply.result?.ok).toBe(true);
      const result = reply.result!;
      if (id === "TT_FRACTALS") {
        expect(Object.values(result.plots).flat()).toHaveLength(0);
        expect(result.markers.length).toBeGreaterThan(0);
      } else {
        expect(
          Object.values(result.plots).reduce((count, points) => count + points.length, 0),
        ).toBeGreaterThan(0);
      }
    },
  );
});


const ctx: IndicatorContext = {
  isDark: true,
  colors: { up: "#0ecb81", down: "#f6465d" },
};

function runSeed(id: string, bars: Candle[], inputs: Record<string, number>) {
  const plugin = findIndicator(id)!;
  const reply = handleRun({
    type: "run",
    id: 1,
    source: builtinSeedSource(plugin),
    candles: bars,
    options: { inputs, timeframe: "5m" },
  });
  expect(reply.result?.ok).toBe(true);
  return reply.result!;
}

describe("built-in marker seeds", () => {
  it("TT_FRACTALS places its marker on the pivot bar, not the confirmation bar", () => {
    const highs = [1, 2, 3, 10, 3, 2, 1];
    const bars: Candle[] = highs.map((high, index) => ({
      time: 1_700_000_000 + index * 300,
      open: 1,
      high,
      low: 0.5,
      close: 1,
      volume: 1,
    }));
    const plugin = findIndicator("TT_FRACTALS")!;
    const inputs = {
      ...defaultsFor(plugin),
      periods: 2,
      bars: 3,
      showShortTerm: 1,
      showIntermediate: 0,
      showLongTerm: 0,
    };
    const native = plugin.compute(bars, inputs, ctx);
    const result = runSeed("TT_FRACTALS", bars, inputs);
    expect(result.markers.map((m) => m.time).sort((a, b) => a - b)).toEqual(
      (native.markers ?? []).map((m) => m.time).sort((a, b) => a - b),
    );
    expect(result.markers.some((m) => m.time === bars[3]!.time)).toBe(true);
    expect(result.markers.some((m) => m.time === bars[4]!.time)).toBe(false);
  });

  it("TT_RSI_DIV marks the pivot bars of the fixture like the native plugin", () => {
    const bars: Candle[] = fixture.slice(0, 1000).map((row) => ({
      time: row.time,
      open: Number(row.open),
      high: Number(row.high),
      low: Number(row.low),
      close: Number(row.close),
      volume: Number(row.volume),
    }));
    const plugin = findIndicator("TT_RSI_DIV")!;
    const inputs = defaultsFor(plugin);
    const native = plugin.compute(bars, inputs, ctx);
    expect((native.markers ?? []).length).toBeGreaterThan(0);
    const result = runSeed("TT_RSI_DIV", bars, inputs);
    const times = new Set(bars.map((bar) => bar.time));
    expect(result.markers.map((m) => m.time).sort((a, b) => a - b)).toEqual(
      (native.markers ?? []).map((m) => m.time).sort((a, b) => a - b),
    );
    for (const marker of result.markers) expect(times.has(marker.time)).toBe(true);
  });
});

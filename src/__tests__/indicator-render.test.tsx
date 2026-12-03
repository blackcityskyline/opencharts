import { renderHook } from "@testing-library/react";
import type { IChartApi, ISeriesApi, CandlestickData, Time } from "lightweight-charts";
import { describe, expect, it, vi } from "vitest";
import { useIndicators } from "../pages/trading/useIndicators.ts";
import type { IndicatorType } from "../lib/indicator-plugins/registry.ts";

/**
 * The renderer is the one place every indicator passes through, so it is worth
 * a check of its own: plugins must reach the chart (series, markers) and a
 * removed plugin must take its series and markers with it.
 */

function fakeChart() {
  const lineSeries: ReturnType<typeof makeSeries>[] = [];
  const histogramSeries: ReturnType<typeof makeSeries>[] = [];
  const chart = {
    addLineSeries: vi.fn(() => {
      const s = makeSeries();
      lineSeries.push(s);
      return s;
    }),
    addHistogramSeries: vi.fn(() => {
      const s = makeSeries();
      histogramSeries.push(s);
      return s;
    }),
    removeSeries: vi.fn(),
  };
  const candles = { createPriceLine: vi.fn(), setMarkers: vi.fn() };
  return { chart, candles, lineSeries, histogramSeries };
}

function makeSeries() {
  return { setData: vi.fn(), createPriceLine: vi.fn() };
}

/** Zigzag with one confirmed intermediate-term fractal (see the plugin suite). */
const zigzag: CandlestickData<Time>[] = [5, 8, 10, 8, 9, 12, 9, 8, 11, 8, 6, 5]
  .map((high, i) => ({
    time: (1_700_000_000 + i * 60) as Time,
    open: high,
    high,
    low: high - 3,
    close: high,
  }))
  .map((c) => c as CandlestickData<Time>);

function mount(ids: IndicatorType[]) {
  const fake = fakeChart();
  const chartRef = { current: fake.chart as unknown as IChartApi };
  const candleRef = { current: fake.candles as unknown as ISeriesApi<"Candlestick"> };
  const hook = renderHook(
    ({ active }: { active: IndicatorType[] }) =>
      useIndicators(chartRef, candleRef, zigzag, active, true),
    { initialProps: { active: ids } },
  );
  return { ...fake, ...hook };
}

describe("indicator renderer", () => {
  it("creates the series a plugin asks for", () => {
    const { lineSeries, candles } = mount(["TT_KC"]);
    expect(lineSeries).toHaveLength(3);
    expect(lineSeries[0]!.setData).toHaveBeenCalled();
    // No markers from a channel indicator, and stale ones are cleared.
    expect(candles.setMarkers).toHaveBeenCalledWith([]);
  });

  it("hands plugin markers to the candle series", () => {
    const { candles } = mount(["TT_FRACTALS"]);
    const markers = candles.setMarkers.mock.calls.at(-1)?.[0] as { shape: string }[];
    expect(markers.length).toBeGreaterThan(0);
    expect(markers[0]!.shape).toBe("arrowDown");
  });

  it("removes the previous plugin's series when it is toggled off", () => {
    const { chart, candles, rerender } = mount(["TT_KC"]);
    const created = chart.addLineSeries.mock.results.length;
    expect(created).toBe(3);

    rerender({ active: ["TT_FRACTALS"] });
    expect(chart.removeSeries).toHaveBeenCalledTimes(3);
    expect(candles.setMarkers.mock.calls.at(-1)?.[0]).not.toHaveLength(0);
  });

  it("ignores an id that no plugin claims, instead of throwing", () => {
    const { lineSeries, candles } = mount(["NOPE" as IndicatorType]);
    expect(lineSeries).toHaveLength(0);
    expect(candles.setMarkers).toHaveBeenCalledWith([]);
  });
});

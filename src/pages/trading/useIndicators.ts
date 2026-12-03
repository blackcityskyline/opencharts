import { useEffect, useRef } from "react";
import type { IChartApi, ISeriesApi, CandlestickData, Time, SeriesMarker } from "lightweight-charts";
import { LineStyle } from "lightweight-charts";
import type { CandleData } from "../../lib/indicators.ts";
import { findIndicator, type IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorContext, LineStyleName, SeriesSpec } from "../../lib/indicator-plugins/types.ts";
import { toIndicatorCandles } from "./utils.ts";
import { CHART_COLORS } from "./constants.ts";

/**
 * Renders whichever indicators are active by asking each plugin for series,
 * levels and markers. There is no per-indicator code here: a new plugin shows
 * up on the chart without touching this file.
 */

const LINE_STYLES: Record<LineStyleName, LineStyle> = {
  solid: LineStyle.Solid,
  dotted: LineStyle.Dotted,
  dashed: LineStyle.Dashed,
};

type RenderedSeries = ISeriesApi<"Line"> | ISeriesApi<"Histogram">;

function renderSeries(
  chart: IChartApi,
  spec: SeriesSpec,
  rendered: RenderedSeries[],
): void {
  const lineStyle = spec.lineStyle ? LINE_STYLES[spec.lineStyle] : LineStyle.Solid;

  if (spec.kind === "histogram") {
    const series = chart.addHistogramSeries({ priceScaleId: spec.scale });
    series.setData(
      spec.points.map((p) => ({
        time: p.time as Time,
        value: p.value,
        color: spec.colorFor?.(p.value) ?? spec.color,
      })),
    );
    rendered.push(series);
  } else {
    const series = chart.addLineSeries({
      color: spec.color,
      lineWidth: (spec.lineWidth ?? 1) as 1 | 2 | 3 | 4,
      lineStyle,
      priceScaleId: spec.scale,
    });
    series.setData(spec.points.map((p) => ({ time: p.time as Time, value: p.value })));
    rendered.push(series);
  }

  const series = rendered[rendered.length - 1];
  for (const level of spec.levels ?? []) {
    series?.createPriceLine({
      price: level.price,
      color: level.color,
      lineWidth: 1,
      lineStyle: level.lineStyle ? LINE_STYLES[level.lineStyle] : LineStyle.Dashed,
      axisLabelVisible: false,
      title: level.title ?? "",
    });
  }
}

export function useIndicators(
  chartRef: React.RefObject<IChartApi | null>,
  candleSeriesRef: React.RefObject<ISeriesApi<"Candlestick"> | null>,
  chartData: CandlestickData<Time>[],
  activeIndicators: IndicatorType[],
  isDark: boolean,
): void {
  const renderedRef = useRef<RenderedSeries[]>([]);
  const colors = isDark ? CHART_COLORS.dark : CHART_COLORS.light;

  useEffect(() => {
    if (!chartRef.current || !candleSeriesRef.current || chartData.length === 0) return;

    const chart = chartRef.current;
    const candleSeries = candleSeriesRef.current;
    const candles: CandleData[] = toIndicatorCandles(chartData);
    const ctx: IndicatorContext = { isDark, colors: { up: colors.up, down: colors.down } };

    for (const series of renderedRef.current) {
      try {
        chart.removeSeries(series);
      } catch {
        /* already removed */
      }
    }
    renderedRef.current = [];

    const markers: SeriesMarker<Time>[] = [];

    for (const id of activeIndicators) {
      const plugin = findIndicator(id);
      if (!plugin) continue;
      const output = plugin.compute(candles, plugin.defaultParams, ctx);

      for (const spec of output.series ?? []) renderSeries(chart, spec, renderedRef.current);

      for (const level of output.levels ?? []) {
        candleSeries.createPriceLine({
          price: level.price,
          color: level.color,
          lineWidth: 1,
          lineStyle: level.lineStyle ? LINE_STYLES[level.lineStyle] : LineStyle.Dashed,
          axisLabelVisible: true,
          title: level.title ?? "",
        });
      }

      for (const marker of output.markers ?? []) {
        markers.push({
          time: marker.time as Time,
          position: marker.position,
          shape: marker.shape,
          color: marker.color,
          text: marker.text,
          size: marker.size,
        });
      }
    }

    // Always replace the marker set, otherwise a removed plugin leaves its
    // arrows behind on the candle series.
    candleSeries.setMarkers(markers);

    // chartRef/candleSeriesRef are stable refs; colours are derived from isDark.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeIndicators, chartData, isDark]);
}

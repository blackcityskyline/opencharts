import { useEffect, useRef } from "react";
import type {
  CandlestickData,
  IChartApi,
  IPriceLine,
  ISeriesApi,
  ISeriesMarkersPluginApi,
  SeriesMarker,
  Time,
} from "lightweight-charts";
import {
  createSeriesMarkers,
  HistogramSeries,
  LineSeries,
  LineStyle,
} from "lightweight-charts";
import type { CandleData, IndicatorPoint } from "../../lib/indicators.ts";
import { findIndicator } from "../../lib/indicator-plugins/registry.ts";
import type {
  IndicatorContext,
  IndicatorInstance,
  LineStyleName,
  SeriesSpec,
} from "../../lib/indicator-plugins/types.ts";
import { toIndicatorCandles } from "./utils.ts";
import { CHART_COLORS } from "./constants.ts";

/**
 * Renders the placed indicators.
 *
 * Overlays live on the price pane; every `below` instance gets its own pane
 * under the chart, so oscillators never cover the candles. The renderer asks a
 * plugin for series/levels/markers and knows nothing about the indicator.
 *
 * Two effects: one reconciles panes and series when the instance list or its
 * settings change, one pushes new data on every candle. Rebuilding on every
 * tick would reshuffle panes and lose the user's pane heights.
 */

const LINE_STYLES: Record<LineStyleName, LineStyle> = {
  solid: LineStyle.Solid,
  dotted: LineStyle.Dotted,
  dashed: LineStyle.Dashed,
};

const DEFAULT_PANE_HEIGHT = 140;

type AnySeries = ISeriesApi<"Line"> | ISeriesApi<"Histogram">;

interface RenderedSeries {
  key: string;
  api: AnySeries;
  levels: IPriceLine[];
}

interface RenderedInstance {
  uid: string;
  paneIndex: number;
  below: boolean;
  series: RenderedSeries[];
  /** Markers of a `below` plugin ride its own series; overlays share the candles. */
  markers: ISeriesMarkersPluginApi<Time> | null;
}

/** Structure signature: rebuild panes only when this changes, not per tick. */
function structureKey(instances: IndicatorInstance[]): string {
  return instances.map((i) => `${i.uid}:${i.type}:${JSON.stringify(i.params)}`).join("|");
}

function addSpecSeries(
  chart: IChartApi,
  spec: SeriesSpec,
  paneIndex: number,
  title?: string,
): AnySeries {
  const style = spec.lineStyle ? LINE_STYLES[spec.lineStyle] : LineStyle.Solid;
  if (spec.kind === "histogram") {
    const series = chart.addSeries(
      HistogramSeries,
      {
        priceScaleId: spec.scale,
        lastValueVisible: false,
        priceLineVisible: false,
        title,
      },
      paneIndex,
    );
    series.setData(
      spec.points.map((p) => ({
        time: p.time as Time,
        value: p.value,
        color: spec.colorFor?.(p.value) ?? spec.color,
      })),
    );
    return series;
  }
  const series = chart.addSeries(
    LineSeries,
    {
      color: spec.color,
      lineWidth: (spec.lineWidth ?? 1) as 1 | 2 | 3 | 4,
      lineStyle: style,
      priceScaleId: spec.scale,
      lastValueVisible: false,
      priceLineVisible: false,
      priceLineStyle: style,
      title,
    },
    paneIndex,
  );
  series.setData(spec.points.map((p) => ({ time: p.time as Time, value: p.value })));
  return series;
}

/** Replace a series' levels instead of stacking a new line on every tick. */
function applyLevels(
  api: AnySeries,
  rendered: RenderedSeries,
  levels: { price: number; color: string; title?: string; lineStyle?: LineStyleName }[],
  axisLabelVisible: boolean,
): void {
  for (const line of rendered.levels) api.removePriceLine(line);
  rendered.levels = levels.map((level) =>
    api.createPriceLine({
      price: level.price,
      color: level.color,
      lineWidth: 1,
      lineStyle: level.lineStyle ? LINE_STYLES[level.lineStyle] : LineStyle.Dashed,
      axisLabelVisible,
      title: level.title ?? "",
    }),
  );
}

function setSeriesData(api: AnySeries, spec: SeriesSpec): void {
  if (spec.kind === "histogram") {
    (api as ISeriesApi<"Histogram">).setData(
      spec.points.map((p) => ({
        time: p.time as Time,
        value: p.value,
        color: spec.colorFor?.(p.value) ?? spec.color,
      })),
    );
    return;
  }
  (api as ISeriesApi<"Line">).setData(
    spec.points.map((p: IndicatorPoint) => ({ time: p.time as Time, value: p.value })),
  );
}

export function useIndicators(
  chartRef: React.RefObject<IChartApi | null>,
  candleSeriesRef: React.RefObject<ISeriesApi<"Candlestick"> | null>,
  chartData: CandlestickData<Time>[],
  instances: IndicatorInstance[],
  isDark: boolean,
  /** Bumped by ChartPanel whenever the chart instance is recreated. */
  chartEpoch: number,
): void {
  const renderedRef = useRef<RenderedInstance[]>([]);
  const overlayMarkersRef = useRef<ISeriesMarkersPluginApi<Time> | null>(null);
  const markersOwnerRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  /** User-resized pane heights, kept across instance and settings changes. */
  const paneHeightsRef = useRef<Map<string, number>>(new Map());
  const dataRef = useRef(chartData);

  // Declared before the structure effect so it reads the current candles.
  useEffect(() => {
    dataRef.current = chartData;
  }, [chartData]);

  const colors = isDark ? CHART_COLORS.dark : CHART_COLORS.light;
  const ctx: IndicatorContext = { isDark, colors: { up: colors.up, down: colors.down } };
  const key = structureKey(instances);

  // ── Reconcile panes and series ─────────────────────────────
  useEffect(() => {
    const chart = chartRef.current;
    if (!chart) return;

    // Capture the total height before touching the panes: mid-rebuild the
    // element reflects the pane set being replaced, not the final layout.
    const chartHeight = chart.chartElement().clientHeight || 400;
    const candles: CandleData[] = toIndicatorCandles(dataRef.current);

    // Read pane heights before tearing anything down, so a settings edit does
    // not reset a pane the user dragged to a different size.
    for (const rendered of renderedRef.current) {
      if (!rendered.below) continue;
      const height = chart.panes()[rendered.paneIndex]?.getHeight();
      if (height && height > 0) paneHeightsRef.current.set(rendered.uid, height);
    }

    for (const rendered of renderedRef.current) {
      for (const series of rendered.series) {
        try {
          chart.removeSeries(series.api);
        } catch {
          /* already gone with the chart */
        }
      }
    }
    renderedRef.current = [];

    // Only our panes: index 0 is the price pane.
    for (let i = chart.panes().length - 1; i >= 1; i--) {
      chart.removePane(i);
    }

    const next: RenderedInstance[] = [];
    for (const instance of instances) {
      const plugin = findIndicator(instance.type);
      if (!plugin) continue;

      let paneIndex = 0;
      if (plugin.pane === "below") {
        paneIndex = chart.addPane(true).paneIndex();
      }

      const output = plugin.compute(candles, instance.params, ctx);
      // The first series names the pane in its legend, TradingView-style.
      const series: RenderedSeries[] = (output.series ?? []).map((spec, i) => ({
        key: spec.key,
        api: addSpecSeries(chart, spec, paneIndex, i === 0 ? plugin.label : undefined),
        levels: [],
      }));

      const entry: RenderedInstance = {
        uid: instance.uid,
        paneIndex,
        below: plugin.pane === "below",
        series,
        markers: null,
      };

      if (entry.below && series[0]) {
        entry.markers = createSeriesMarkers(series[0].api, []);
      }
      next.push(entry);
    }

    // Distribute heights as stretch ratios. `setHeight` reads the *previous*
    // layout heights, so calling it once per pane squeezes the earlier panes;
    // ratios are absolute and survive the model not having been laid out yet.
    const belowHeights = instances.map(
      (i) => paneHeightsRef.current.get(i.uid) ?? DEFAULT_PANE_HEIGHT,
    );
    const sumBelow = belowHeights.reduce((a, b) => a + b, 0);
    // Below panes may not eat the chart: on a short window three oscillators
    // would leave the candles a sliver. Shrink them together past the budget.
    const budget = chartHeight * 0.55;
    const scale = sumBelow > budget ? budget / sumBelow : 1;
    const mainHeight = Math.max(80, chartHeight - 28 - sumBelow * scale);
    chart.panes()[0]?.setStretchFactor(mainHeight);
    belowHeights.forEach((height, i) =>
      chart.panes()[i + 1]?.setStretchFactor(height * scale),
    );

    // Overlay markers share the candle series, so they need one plugin.
    const candleSeries = candleSeriesRef.current;
    if (candleSeries && markersOwnerRef.current !== candleSeries) {
      markersOwnerRef.current = candleSeries;
      overlayMarkersRef.current = createSeriesMarkers(candleSeries, []);
    }

    renderedRef.current = next;
    // chartData is read through dataRef: data changes must not rebuild panes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chartRef, candleSeriesRef, key, isDark, chartEpoch, instances]);

  // ── Push data, levels and markers ──────────────────────────
  useEffect(() => {
    const chart = chartRef.current;
    if (!chart) return;

    const candles: CandleData[] = toIndicatorCandles(chartData);
    const byUid = new Map(renderedRef.current.map((r) => [r.uid, r]));
    const overlayMarkers: SeriesMarker<Time>[] = [];

    for (const instance of instances) {
      const rendered = byUid.get(instance.uid);
      const plugin = findIndicator(instance.type);
      if (!rendered || !plugin) continue;

      const output = plugin.compute(candles, instance.params, ctx);
      const specs = output.series ?? [];
      const anchor = rendered.series[0];

      // Output levels sit on the instance's first series: its pane's price
      // scale for a `below` plugin, the price pane for an overlay.
      for (const spec of specs) {
        const target = rendered.series.find((s) => s.key === spec.key);
        if (!target) continue;
        setSeriesData(target.api, spec);
        const levels =
          target === anchor ? [...(spec.levels ?? []), ...(output.levels ?? [])] : spec.levels ?? [];
        applyLevels(target.api, target, levels, levels.length > 0);
      }

      const markers = (output.markers ?? []).map((m) => ({
        time: m.time as Time,
        position: m.position,
        shape: m.shape,
        color: m.color,
        text: m.text,
        size: m.size,
      }));

      if (rendered.below) rendered.markers?.setMarkers(markers);
      else overlayMarkers.push(...markers);
    }

    overlayMarkers.sort((a, b) => (a.time as number) - (b.time as number));
    overlayMarkersRef.current?.setMarkers(overlayMarkers);
    // Refs and ctx are derived from the deps; the instance list is the trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chartRef, chartData, key, isDark, instances]);
}

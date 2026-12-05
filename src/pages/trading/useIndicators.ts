import { useEffect, useRef, useState } from "react";
import type { MutableRefObject } from "react";
import type {
  CandlestickData,
  HistogramData,
  IChartApi,
  IPaneApi,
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
import { playAlertBeep } from "../../lib/chart-plugins/drawing-tools/line-alerts.ts";
import type { CandleData, IndicatorPoint } from "../../lib/indicators.ts";
import { compileSource } from "../../lib/indicator-plugins/custom-source.ts";
import { rootInstance } from "../../lib/indicator-plugins/instances.ts";
import { findIndicator } from "../../lib/indicator-plugins/registry.ts";
import { levelsLook, markersLook, seriesLook } from "../../lib/indicator-plugins/style.ts";
import type {
  IndicatorContext,
  IndicatorInstance,
  IndicatorPlugin,
  LineStyleName,
  SeriesLook,
  SeriesSpec,
} from "../../lib/indicator-plugins/types.ts";
import { toast } from "../../services/toast.ts";
import type { Timeframe } from "./constants.ts";
import { CHART_COLORS } from "./constants.ts";
import { visibleOnInterval } from "./indicator-visibility.ts";
import {
  fitPaneHeights,
  MIN_INDICATOR_PANE_HEIGHT,
  MIN_PRICE_PANE_HEIGHT,
  splitPaneStretch,
} from "./pane-layout.ts";
import { toIndicatorCandles } from "./utils.ts";

/**
 * Renders the placed indicators.
 *
 * Overlays live on the price pane; a pane instance gets its own pane above or
 * below the chart, so oscillators never cover the candles. Children share the
 * pane of the instance they were added to. The renderer asks a plugin for
 * series/levels/markers and knows nothing about the indicator.
 *
 * Two effects: one reconciles panes and series when the instance list or its
 * settings change, one pushes new data on every candle. Rebuilding on every
 * tick would reshuffle panes and lose the user's pane heights.
 */

type Placement = "overlay" | "below" | "above";

/** Live-refresh handles for the Volume indicator's up/down histograms. */
export interface VolumeSeriesPair {
  up: ISeriesApi<"Histogram"> | null;
  down: ISeriesApi<"Histogram"> | null;
}

/** A pane's top-left anchor for the DOM legends rendered by ChartPanel. */
export interface PaneLegendAnchor {
  key: string;
  placement: Placement;
  pane: IPaneApi<Time>;
}

const LINE_STYLES: Record<LineStyleName, LineStyle> = {
  solid: LineStyle.Solid,
  dotted: LineStyle.Dotted,
  dashed: LineStyle.Dashed,
};

const DEFAULT_PANE_HEIGHT = 140;
const PRICE_ANCHOR = "__price";

type AnySeries = ISeriesApi<"Line"> | ISeriesApi<"Histogram">;

interface RenderedSeries {
  key: string;
  api: AnySeries;
  levels: IPriceLine[];
}

interface RenderedInstance {
  uid: string;
  rootUid: string;
  paneIndex: number;
  pane: IPaneApi<Time> | null;
  placement: Placement;
  series: RenderedSeries[];
  /** Markers of a pane plugin ride its own series; overlays share the candles. */
  markers: ISeriesMarkersPluginApi<Time> | null;
}

/** The instance at the top of a child chain. */
function rootOf(instances: IndicatorInstance[], instance: IndicatorInstance): IndicatorInstance {
  return rootInstance(instances, instance);
}

/** Structure signature: rebuild panes only when this changes, not per tick. */
function structureKey(instances: IndicatorInstance[], timeframe: Timeframe): string {
  return (
    timeframe +
    "|" +
    instances
      .map((i) =>
        [
          i.uid,
          i.type,
          i.pane ?? "",
          i.visible === false ? "h" : "v",
          i.parentUid ?? "",
          i.pinScale ?? "",
          i.intervals ? `${i.intervals.mode}@${i.intervals.base}` : "",
          i.source ?? "",
          JSON.stringify(i.params),
          JSON.stringify(i.style ?? null),
        ].join(":"),
      )
      .join("|")
  );
}

function placementOf(root: IndicatorInstance): Placement {
  if (root.pane) return root.pane;
  const plugin = findIndicator(root.type);
  if (!plugin || plugin.pane === "overlay") return "overlay";
  return plugin.pane;
}

/** A pinned overlay scale id shared by every instance in the pane. */
function pinnedScaleId(
  instance: IndicatorInstance,
  rootUid: string,
  fallback: string,
): { id: string; hidden: boolean } {
  if (instance.pinScale === "newLeft") return { id: "left", hidden: false };
  if (instance.pinScale === "newRight") return { id: `ind-${rootUid}`, hidden: false };
  if (instance.pinScale === "none") return { id: `ind-${rootUid}-none`, hidden: true };
  return { id: fallback, hidden: false };
}

function addSpecSeries(
  chart: IChartApi,
  spec: SeriesSpec,
  paneIndex: number,
  scaleId: string,
  look: SeriesLook,
): AnySeries {
  const lineStyle = look.lineStyle ?? spec.lineStyle;
  const style = lineStyle ? LINE_STYLES[lineStyle] : LineStyle.Solid;
  const color = look.color ?? spec.color;
  if (spec.kind === "histogram") {
    const series = chart.addSeries(
      HistogramSeries,
      {
        priceScaleId: scaleId,
        lastValueVisible: false,
        priceLineVisible: false,
      },
      paneIndex,
    );
    series.setData(
      spec.points.map((p) => ({
        time: p.time as Time,
        value: p.value,
        color: look.color ?? spec.colorFor?.(p.value) ?? spec.color,
      })),
    );
    return series;
  }
  const series = chart.addSeries(
    LineSeries,
    {
      color,
      lineWidth: (look.lineWidth ?? spec.lineWidth ?? 1) as 1 | 2 | 3 | 4,
      lineStyle: style,
      priceScaleId: scaleId,
      lastValueVisible: false,
      priceLineVisible: false,
      priceLineStyle: style,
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
  look: { color?: string; lineStyle?: LineStyleName },
): void {
  for (const line of rendered.levels) api.removePriceLine(line);
  rendered.levels = levels.map((level) => {
    const lineStyle = look.lineStyle ?? level.lineStyle;
    return api.createPriceLine({
      price: level.price,
      color: look.color ?? level.color,
      lineWidth: 1,
      lineStyle: lineStyle ? LINE_STYLES[lineStyle] : LineStyle.Dashed,
      axisLabelVisible,
      title: level.title ?? "",
    });
  });
}

function setSeriesData(api: AnySeries, spec: SeriesSpec, look: SeriesLook): void {
  if (spec.kind === "histogram") {
    (api as ISeriesApi<"Histogram">).setData(
      spec.points.map((p) => ({
        time: p.time as Time,
        value: p.value,
        color: look.color ?? spec.colorFor?.(p.value) ?? spec.color,
      })),
    );
    return;
  }
  (api as ISeriesApi<"Line">).setData(
    spec.points.map((p: IndicatorPoint) => ({ time: p.time as Time, value: p.value })),
  );
}

/** The instance's edited source when it compiles, otherwise the plugin's own. */
function computeFor(instance: IndicatorInstance, plugin: IndicatorPlugin) {
  if (!instance.source) return plugin.compute;
  return compileSource(instance.source) ?? plugin.compute;
}

/** Alerts fire once per session, on the anchor series' last two values. */
function fireAlerts(
  instance: IndicatorInstance,
  specs: SeriesSpec[],
  timeframe: Timeframe,
  fired: Set<string>,
): void {
  const alerts = instance.alerts;
  if (!alerts || alerts.length === 0) return;
  const points = specs[0]?.points ?? [];
  const current = points.at(-1)?.value;
  const previous = points.at(-2)?.value;
  if (current === undefined) return;
  for (const alert of alerts) {
    if (fired.has(alert.id)) continue;
    if (alert.interval && alert.interval !== timeframe) continue;
    if (alert.expiration !== null && Date.now() > alert.expiration) continue;
    const hit =
      alert.condition === "greater"
        ? current > alert.value
        : alert.condition === "less"
          ? current < alert.value
          : previous === undefined
            ? false
            : alert.condition === "crossingUp"
              ? previous <= alert.value && current > alert.value
              : previous >= alert.value && current < alert.value;
    if (!hit) continue;
    fired.add(alert.id);
    playAlertBeep();
    toast.info(
      alert.message || `${instance.type} alert`,
      `${alert.condition} ${alert.value} on ${timeframe}`,
    );
  }
}

export function useIndicators(
  chartRef: React.RefObject<IChartApi | null>,
  candleSeriesRef: React.RefObject<ISeriesApi<"Candlestick"> | null>,
  chartData: CandlestickData<Time>[],
  instances: IndicatorInstance[],
  isDark: boolean,
  /** Bumped by ChartPanel whenever the chart instance is recreated. */
  chartEpoch: number,
  timeframe: Timeframe,
  volumeData: readonly HistogramData<Time>[] = [],
  volumeOutRef?: MutableRefObject<VolumeSeriesPair>,
): PaneLegendAnchor[] {
  const renderedRef = useRef<RenderedInstance[]>([]);
  const overlayMarkersRef = useRef<ISeriesMarkersPluginApi<Time> | null>(null);
  const markersOwnerRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  /** User-resized pane heights, kept across instance and settings changes. */
  const paneHeightsRef = useRef<Map<string, number>>(new Map());
  const dataRef = useRef(chartData);
  const volumeRef = useRef(volumeData);
  const firedRef = useRef<Set<string>>(new Set());
  const [anchors, setAnchors] = useState<PaneLegendAnchor[]>([]);

  // Declared before the structure effect so it reads the current candles.
  useEffect(() => {
    dataRef.current = chartData;
  }, [chartData]);
  useEffect(() => {
    volumeRef.current = volumeData;
  }, [volumeData]);

  const colors = isDark ? CHART_COLORS.dark : CHART_COLORS.light;
  const ctx: IndicatorContext = { isDark, colors: { up: colors.up, down: colors.down } };
  const key = structureKey(instances, timeframe);

  // ── Reconcile panes and series ─────────────────────────────
  useEffect(() => {
    const chart = chartRef.current;
    if (!chart) return;

    // Capture the total height before touching the panes: mid-rebuild the
    // element reflects the pane set being replaced, not the final layout.
    const chartHeight = chart.chartElement().clientHeight || 400;
    const candles: CandleData[] = toIndicatorCandles(dataRef.current, volumeRef.current);

    // Read pane heights before tearing anything down, so a settings edit does
    // not reset a pane the user dragged to a different size.
    for (const rendered of renderedRef.current) {
      if (rendered.placement === "overlay") continue;
      const height = rendered.pane?.getHeight();
      if (height && height > 0) paneHeightsRef.current.set(rendered.rootUid, height);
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
    if (volumeOutRef) volumeOutRef.current = { up: null, down: null };

    // Remove our panes but keep the one that owns the candles: pane instances
    // may sit above it now, so its index is not assumed to be 0.
    const candleSeries = candleSeriesRef.current;
    const pricePane =
      (candleSeries
        ? chart.panes().find((pane) => pane.getSeries().includes(candleSeries))
        : undefined) ?? chart.panes()[0];
    for (let i = chart.panes().length - 1; i >= 0; i--) {
      if (chart.panes()[i] !== pricePane) chart.removePane(i);
    }

    // Root visibility gates the whole family: hiding a parent hides children.
    const roots = new Map(
      instances.map((instance) => [instance.uid, rootOf(instances, instance)]),
    );
    const visible = instances.filter((instance) => {
      const root = roots.get(instance.uid) ?? instance;
      return (
        instance.visible !== false &&
        root.visible !== false &&
        visibleOnInterval(root, timeframe)
      );
    });

    const groups = new Map<
      string,
      { placement: Placement; pane: IPaneApi<Time> | null }
    >();
    const next: RenderedInstance[] = [];

    for (const instance of visible) {
      const plugin = findIndicator(instance.type);
      if (!plugin) continue;
      const root = roots.get(instance.uid) ?? instance;
      const placement = placementOf(root);

      let group = groups.get(root.uid);
      if (!group) {
        group = { placement, pane: placement === "overlay" ? null : chart.addPane(true) };
        groups.set(root.uid, group);
      }
      const paneIndex = group.pane?.paneIndex() ?? 0;

      const output = computeFor(instance, plugin)(candles, instance.params, ctx);
      const series: RenderedSeries[] = (output.series ?? []).map((spec) => {
        const scale = pinnedScaleId(instance, root.uid, spec.scale);
        const api = addSpecSeries(chart, spec, paneIndex, scale.id, seriesLook(instance.style, spec.key));
        if (scale.hidden) group.pane?.priceScale(scale.id).applyOptions({ visible: false });
        return { key: spec.key, api, levels: [] };
      });

      const entry: RenderedInstance = {
        uid: instance.uid,
        rootUid: root.uid,
        paneIndex,
        pane: group.pane,
        placement,
        series,
        markers: null,
      };

      if (entry.placement !== "overlay" && series[0]) {
        entry.markers = createSeriesMarkers(series[0].api, []);
      }
      if (instance.type === "VOL" && volumeOutRef) {
        const histogram = (key: string) =>
          series.find((s) => s.key === key)?.api as ISeriesApi<"Histogram"> | undefined ?? null;
        volumeOutRef.current = { up: histogram("up"), down: histogram("down") };
      }
      next.push(entry);
    }

    // Panes are only ever appended to the bottom. Lift the `above` ones to the
    // top in instance order; every earlier move leaves the placed ones alone.
    [...groups.values()]
      .filter((group) => group.placement === "above")
      .forEach((group, index) => group.pane?.moveTo(index));

    // Moving a pane changes its index; read every final index back once.
    for (const entry of next) {
      if (entry.pane) entry.paneIndex = entry.pane.paneIndex();
    }

    // Distribute heights as stretch ratios. `setHeight` reads the *previous*
    // layout heights, so calling it once per pane squeezes the earlier panes;
    // ratios are absolute and survive the model not having been laid out yet.
    const paneGroups = [...groups.entries()].filter(([, group]) => group.pane !== null);
    const requested = paneGroups.map(
      ([rootUid]) => paneHeightsRef.current.get(rootUid) ?? DEFAULT_PANE_HEIGHT,
    );
    // Pane indicators may not eat the chart: on a short window three
    // oscillators would leave the candles a sliver. Same rule after a drag.
    const fit = fitPaneHeights(chartHeight, requested);
    pricePane?.setStretchFactor(fit.priceHeight);
    paneGroups.forEach(([, group], i) => group.pane?.setStretchFactor(fit.heights[i]!));

    // Overlay markers share the candle series, so they need one plugin.
    if (candleSeries && markersOwnerRef.current !== candleSeries) {
      markersOwnerRef.current = candleSeries;
      overlayMarkersRef.current = createSeriesMarkers(candleSeries, []);
    }

    renderedRef.current = next;

    const nextAnchors: PaneLegendAnchor[] = [];
    if (pricePane) nextAnchors.push({ key: PRICE_ANCHOR, placement: "overlay", pane: pricePane });
    for (const [rootUid, group] of groups) {
      if (group.pane) nextAnchors.push({ key: rootUid, placement: group.placement, pane: group.pane });
    }
    // The effect may run again for an unrelated dep; a fresh array would
    // re-render the legend forever, so keep the old one when nothing moved.
    setAnchors((prev) => {
      if (prev.length !== nextAnchors.length) return nextAnchors;
      const same = prev.every(
        (anchor, i) =>
          anchor.key === nextAnchors[i]!.key &&
          anchor.placement === nextAnchors[i]!.placement &&
          anchor.pane === nextAnchors[i]!.pane,
      );
      return same ? prev : nextAnchors;
    });
    // chartData is read through dataRef: data changes must not rebuild panes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chartRef, candleSeriesRef, key, isDark, chartEpoch]);

  // ── Resize panes after a separator or axis drag ────────────
  // The library drags pane separators itself and exposes no resize event, so
  // the budget is enforced when the pointer is released: without this a drag
  // could starve the candles or push the panes past their share.
  //
  // The library's value-axis drag only rescales prices, so an indicator pane
  // could not be resized by its axis. Take that gesture over on indicator
  // panes: the drag moves height between the pane and the price pane, and the
  // price axis keeps its zoom.
  useEffect(() => {
    const chart = chartRef.current;
    const candleSeries = candleSeriesRef.current;
    if (!chart || !candleSeries) return;
    const element = chart.chartElement();
    if (typeof element?.addEventListener !== "function") return;

    const pricePane = () => chart.panes().find((pane) => pane.getSeries().includes(candleSeries));

    const entries = () => {
      const groups = new Map<string, IPaneApi<Time>>();
      for (const rendered of renderedRef.current) {
        if (rendered.pane) groups.set(rendered.rootUid, rendered.pane);
      }
      return [...groups.entries()];
    };

    // Fit `heights` into the budget, apply the ratios and keep them for the
    // next rebuild.
    const settle = (heights: number[]) => {
      const price = pricePane();
      const list = entries();
      if (!price || list.length === 0) return;
      const chartHeight = element.clientHeight || 400;
      const fit = fitPaneHeights(chartHeight, heights);
      price.setStretchFactor(fit.priceHeight);
      list.forEach(([, pane], i) => pane.setStretchFactor(fit.heights[i]!));
      // Keep the clamped numbers: the next rebuild starts from what is on
      // screen rather than from the size the drag asked for.
      list.forEach(([rootUid], i) => paneHeightsRef.current.set(rootUid, fit.heights[i]!));
    };

    // A separator drag has already written the layout, so its heights are
    // current by pointer-up.
    const settleScreen = () => settle(entries().map(([, pane]) => pane.getHeight()));

    let drag: {
      pane: IPaneApi<Time>;
      price: IPaneApi<Time>;
      startY: number;
      paneStretch: number;
      priceStretch: number;
      pixelStretch: number;
    } | null = null;

    const axisDragStart = (event: MouseEvent) => {
      if (event.button !== 0) return;
      const box = element.getBoundingClientRect();
      // The axis is everything right of the pane; a drag there is ours.
      if (event.clientX - box.left < chart.timeScale().width()) return;
      const y = event.clientY - box.top;
      let top = 0;
      let pane: IPaneApi<Time> | null = null;
      for (const candidate of chart.panes()) {
        const height = candidate.getHeight();
        if (y >= top && y < top + height) {
          pane = candidate;
          break;
        }
        top += height + 1; // + separator row
      }
      const price = pricePane();
      if (!pane || !price || pane === price) return;
      const totalStretch = pane.getStretchFactor() + price.getStretchFactor();
      const totalHeight = pane.getHeight() + price.getHeight();
      drag = {
        pane,
        price,
        startY: event.clientY,
        paneStretch: pane.getStretchFactor(),
        priceStretch: price.getStretchFactor(),
        // Move in stretch units: the panes are sized by ratio, not by pixel.
        pixelStretch: totalHeight > 0 ? totalStretch / totalHeight : 1,
      };
      event.preventDefault();
      event.stopPropagation();
    };

    const axisDragMove = (event: MouseEvent) => {
      if (!drag) return;
      const next = splitPaneStretch(
        drag.paneStretch,
        drag.priceStretch,
        (event.clientY - drag.startY) * drag.pixelStretch,
        MIN_INDICATOR_PANE_HEIGHT * drag.pixelStretch,
        MIN_PRICE_PANE_HEIGHT * drag.pixelStretch,
      );
      drag.pane.setStretchFactor(next.pane);
      drag.price.setStretchFactor(next.price);
    };

    const axisDragEnd = () => {
      if (!drag) return;
      drag = null;
      // The drag just wrote stretch factors; the laid-out heights still show
      // the previous frame in a background tab, so settle from the ratios.
      settle(entries().map(([, pane]) => pane.getStretchFactor()));
    };

    element.addEventListener("pointerup", settleScreen);
    element.addEventListener("pointercancel", settleScreen);
    element.addEventListener("mousedown", axisDragStart, true);
    window.addEventListener("mousemove", axisDragMove);
    window.addEventListener("mouseup", axisDragEnd);
    return () => {
      element.removeEventListener("pointerup", settleScreen);
      element.removeEventListener("pointercancel", settleScreen);
      element.removeEventListener("mousedown", axisDragStart, true);
      window.removeEventListener("mousemove", axisDragMove);
      window.removeEventListener("mouseup", axisDragEnd);
    };
  }, [chartRef, candleSeriesRef, chartEpoch, key]);

  // ── Push data, levels and markers ──────────────────────────
  useEffect(() => {
    const chart = chartRef.current;
    if (!chart) return;

    const candles: CandleData[] = toIndicatorCandles(chartData, volumeData);
    const byUid = new Map(renderedRef.current.map((r) => [r.uid, r]));
    const overlayMarkers: SeriesMarker<Time>[] = [];

    for (const instance of instances) {
      const rendered = byUid.get(instance.uid);
      const plugin = findIndicator(instance.type);
      if (!rendered || !plugin) continue;

      const output = computeFor(instance, plugin)(candles, instance.params, ctx);
      const specs = output.series ?? [];
      const anchor = rendered.series[0];

      // Output levels sit on the instance's first series: its pane's price
      // scale for a pane plugin, the price pane for an overlay.
      for (const spec of specs) {
        const target = rendered.series.find((s) => s.key === spec.key);
        if (!target) continue;
        setSeriesData(target.api, spec, seriesLook(instance.style, spec.key));
        const levels =
          target === anchor ? [...(spec.levels ?? []), ...(output.levels ?? [])] : spec.levels ?? [];
        applyLevels(target.api, target, levels, levels.length > 0, levelsLook(instance.style));
      }

      const markerLook = markersLook(instance.style);
      const markers = (output.markers ?? []).map((m) => ({
        time: m.time as Time,
        position: m.position,
        shape: m.shape,
        color: markerLook.color ?? m.color,
        text: m.text,
        size: m.size,
      }));

      if (rendered.placement !== "overlay") rendered.markers?.setMarkers(markers);
      else overlayMarkers.push(...markers);

      fireAlerts(instance, specs, timeframe, firedRef.current);
    }

    overlayMarkers.sort((a, b) => (a.time as number) - (b.time as number));
    overlayMarkersRef.current?.setMarkers(overlayMarkers);
    // Refs and ctx are derived from the deps; the instance list is the trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chartRef, chartData, volumeData, instances, isDark, timeframe]);

  return anchors;
}

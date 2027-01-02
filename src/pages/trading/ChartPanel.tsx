import { useQueryClient } from "@tanstack/react-query";
import { TOKENS } from "../../styles/tokens.ts";
import { attachTradeLayer, type TradeLayer } from "../../components/trading/trade-chart-layer.ts";
import { isTickVolumeSource } from "../../lib/indicators.ts";
import {
  compareSymbolPercent,
  compareSymbolSupported,
  firstVisibleBaseIndex,
  type CompareBar,
} from "../../lib/compare-symbol.ts";
import type { SettingsSection } from "./SettingsHub.tsx";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import {
  type CandlestickData,
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  createChart,
  createSeriesMarkers,
  createTextWatermark,
  type HistogramData,
  type IChartApi,
  type IPriceLine,
  type ISeriesApi,
  type ISeriesMarkersPluginApi,
  type ISeriesPrimitive,
  type ITextWatermarkPluginApi,
  LineSeries,
  LineStyle,
  type LogicalRange,
  type SeriesMarker,
  type Time,
  type TickMarkType,
} from "lightweight-charts";
import { Clock, ListTree, Newspaper, Settings2 } from "lucide-react";
import {
  REPORT_FOCUS_EVENT,
  REPORT_TRADES_EVENT,
  type ReportFocusDetail,
  type ReportTrade,
  type ReportTradesDetail,
  sameSymbol,
} from "../../ocd/report-overlay.ts";
import {
  type Dispatch,
  type MouseEvent as ReactMouseEvent,
  type SetStateAction,
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  updateChartPreferences,
  useChartPreferences,
} from "../../hooks/useChartPreferences.ts";
import { BandsIndicator } from "../../lib/chart-plugins/bands-indicator/bands-indicator.ts";
import {
  type PricePlate,
  PricePlateStack,
} from "../../lib/chart-plugins/price-plates.ts";
import { DeltaTooltipPrimitive } from "../../lib/chart-plugins/delta-tooltip/delta-tooltip.ts";
import {
  detectEvents,
  playAlertBeep,
} from "../../lib/chart-plugins/drawing-tools/line-alerts.ts";
import {
  DrawingToolsManager,
  REPLAY_ARM_CURSOR,
} from "../../lib/chart-plugins/drawing-tools/manager.ts";
import { localAlertsEnabled } from "../../ocd/alerts.ts";
import { CrosshairHighlightPrimitive } from "../../lib/chart-plugins/highlight-bar-crosshair/highlight-bar-crosshair.ts";
import { SessionBreaks } from "../../lib/chart-plugins/session-breaks/session-breaks.ts";
import { SessionHighlighting } from "../../lib/chart-plugins/session-highlighting/session-highlighting.ts";
import { defaultTimeAxisLabel } from "../../lib/chart-plugins/time-axis-marks/marks.ts";
import { TimeAxisMarks } from "../../lib/chart-plugins/time-axis-marks/primitive.ts";
import { useNewsBubbles } from "../../lib/chart-plugins/news-bubbles/useNewsBubbles.ts";
import { TooltipPrimitive } from "../../lib/chart-plugins/tooltip/tooltip.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import type { ZOrderMove } from "../../lib/indicator-plugins/instances.ts";
import type { IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import { uid } from "../../lib/uid.ts";
import { cn } from "../../lib/utils.ts";
import { api } from "../../services/api.ts";
import { useTradingStore } from "../../services/store.tsx";
import { queryKeys } from "../../services/queries.ts";
import type { Candle, Order, Position, Symbol } from "../../services/schemas.ts";
import { toast } from "../../services/toast.ts";
import {
  chartThemeFor,
  type ChartColors,
  type DrawingLine,
  type DrawingTool,
  type MagnetMode,
  mergeChartColors,
  TF_INTERVAL_MS,
  type Timeframe,
  timeframeMeta,
} from "./constants.ts";
import { clockText, resolveZone } from "./chart-timezone.ts";
import { TimezoneClock } from "./TimezoneClock.tsx";
import {
  releaseActiveChart,
  setActiveChart,
  setActiveSelection,
} from "./chart-snapshot.ts";
import type { VolumeSeriesPair } from "./useIndicators.ts";
import { startReplayAtBar } from "./replay-actions.ts";
import {
  LAB_TRADE_EVENT,
  labTradeDrawing,
  type LabTradeFocus,
} from "./lab-trade-chart.ts";
import { activateLabPosition } from "../../lib/lab-position-trade.ts";
import { DrawingsPrimitive } from "../../lib/chart-plugins/drawing-tools/drawings-primitive.ts";
import { barCenterX, barTimeToSec, randomBarTime } from "./replay-start.ts";
import { followRange, followScrollNeeded } from "./replay-follow.ts";
import {
  DrawingContextMenu,
  DrawingFloatingToolbar,
  DrawingSettingsDialog,
  DeleteAlertChoice,
} from "./DrawingToolsOverlay.tsx";
import { DRAWING_STYLES_EVENT, getStyleDefaults } from "./drawingStyles.ts";
import { planDrawingDelete, type DrawingDeletePlan } from "./drawing-delete.ts";
import { useChallengeLevels } from "./useChallengeLevels.ts";
import { useIndicators } from "./useIndicators.ts";
import { useNewsOverlay } from "./useNewsOverlay.ts";
import { useSlTpDrag } from "./useSlTpDrag.ts";
import {
  formatCountdown,
  getCandleBucketTime,
  getMinMove,
  spreadInPips,
  toUnixMs,
  toUnixSeconds,
} from "./utils.ts";

// Surfaces that only appear after a click or a tab switch — settings, the
// indicator legend/SDK editor, the risk bar — are fetched when they mount
// (docs/ROADMAP.md → 47.1). The chart, toolbar, watchlist and quotes stay eager.
const SettingsHub = lazy(() =>
  import("./SettingsHub.tsx").then((module) => ({ default: module.SettingsHub })),
);
const ChartContextMenu = lazy(() =>
  import("./ChartContextMenu.tsx").then((module) => ({ default: module.ChartContextMenu })),
);
const IndicatorLegends = lazy(() =>
  import("./IndicatorLegends.tsx").then((module) => ({ default: module.IndicatorLegends })),
);
const IndicatorSettingsPanel = lazy(() =>
  import("./IndicatorSettingsPanel.tsx").then((module) => ({
    default: module.IndicatorSettingsPanel,
  })),
);
const TradeRiskBar = lazy(() =>
  import("../../components/trading/TradeRiskBar.tsx").then((module) => ({
    default: module.TradeRiskBar,
  })),
);
const NewsOverlay = lazy(() =>
  import("./NewsOverlay.tsx").then((module) => ({ default: module.NewsOverlay })),
);
const ObjectTreePanel = lazy(() =>
  import("./ObjectTreePanel.tsx").then((module) => ({ default: module.ObjectTreePanel })),
);
const DrawingToolRail = lazy(() =>
  import("./DrawingToolRail.tsx").then((module) => ({ default: module.DrawingToolRail })),
);

// ── Staleness recovery ─────────────────────────────────────────────────────
// Shared by the live-candle and tick-smoothing effects so either path can
// trigger a REST refetch when the chart falls more than 1.5 intervals behind
// wall-clock. Throttled to ≤1 refetch per 3 s across both callers.
function requestGapRefetch(
  refAtRef: { current: number },
  qc: ReturnType<typeof useQueryClient>,
  symbol: string,
  timeframe: string,
): void {
  const now = Date.now();
  if (now - refAtRef.current <= 3_000) return;
  refAtRef.current = now;
  qc.invalidateQueries({ queryKey: queryKeys.market.candles(symbol, timeframe) });
}

// ── Scroll-triggered history loading ─────────────────────────
// When the user scrolls to the left edge of loaded data, fetch the preceding
// window from the candle API and prepend it so the chart extends seamlessly.

const LOAD_MORE_THRESHOLD = 20; // trigger when fewer than N bars remain on the left
const LOAD_MORE_WINDOW = 500; // how many interval-widths to fetch per extension

type LoadMoreState = {
  loading: boolean;
  noMoreData: boolean;
  lastFetchedBeforeMs: number;
  // When > 0, use this as toMs for the next fetch instead of getSeriesOldestMs.
  // Set after an empty-range response so we skip over gaps (e.g. Forex weekends)
  // rather than permanently locking noMoreData on the first empty window.
  fetchFromMs: number;
  /** Consecutive empty windows; bounded so we stop probing past the dataset. */
  emptyWindows: number;
};

// A Forex weekend spans at most ~3 days, so a handful of empty windows in a row
// means the history really has ended rather than a gap. Without this bound the
// loader kept walking backwards one window per scroll forever.
const MAX_EMPTY_WINDOWS = 4;

function getSeriesOldestMs(series: ISeriesApi<"Candlestick">): number {
  const data = series.data();
  return data.length === 0 ? 0 : (data[0]!.time as number) * 1_000;
}

function isLoadMoreEligible(
  state: LoadMoreState,
  series: ISeriesApi<"Candlestick">,
  range: LogicalRange,
): boolean {
  if (state.loading || state.noMoreData) return false;
  const barsInfo = series.barsInLogicalRange(range);
  if ((barsInfo?.barsBefore ?? Number.POSITIVE_INFINITY) > LOAD_MORE_THRESHOLD) return false;
  // A shifted window from a previous empty-range response is always eligible —
  // we need to try the window before the gap (e.g. before a Forex weekend).
  if (state.fetchFromMs > 0) return true;
  const oldestMs = getSeriesOldestMs(series);
  if (oldestMs === 0) return false;
  return state.lastFetchedBeforeMs === 0 || oldestMs < state.lastFetchedBeforeMs;
}

function fetchOlderRange(
  symbol: string,
  timeframe: string,
  toMs: number,
  state: LoadMoreState,
  onLoaded: (bars: Candle[]) => void,
): void {
  const windowMs = LOAD_MORE_WINDOW * (TF_INTERVAL_MS[timeframe as Timeframe] ?? 60_000);
  api
    .getCandles(symbol, timeframe, undefined, { fromMs: toMs - windowMs, toMs })
    .then((bars) => {
      if (bars.length === 0) {
        // Empty window — could be a gap (e.g. Forex weekend) rather than true
        // end of history. Shift the fetch boundary back one more window so the
        // next scroll event tries the range before this gap instead of stopping,
        // but give up once several windows in a row come back empty.
        state.emptyWindows += 1;
        const nextToMs = toMs - windowMs;
        if (nextToMs > 0 && state.emptyWindows < MAX_EMPTY_WINDOWS) {
          state.fetchFromMs = nextToMs;
        } else {
          state.noMoreData = true;
        }
      } else {
        state.emptyWindows = 0;
        onLoaded(bars as Candle[]);
      }
    })
    .catch(() => {
      // Reset the fetch boundary so the user can retry by scrolling again.
      // Without this, a transient network error permanently blocks history
      // loading for the current view (lastFetchedBeforeMs stays set but no
      // bars were prepended, so the eligibility guard never clears).
      state.lastFetchedBeforeMs = 0;
    })
    .finally(() => {
      state.loading = false;
    });
}

function makeHistoryLoader(
  symbol: string,
  timeframeRef: { current: string },
  seriesRef: { current: ISeriesApi<"Candlestick"> | null },
  stateRef: { current: LoadMoreState },
  onLoaded: (bars: Candle[]) => void,
): (range: LogicalRange | null) => void {
  return (range) => {
    const series = seriesRef.current;
    if (!range || !series) return;
    const state = stateRef.current;
    if (!isLoadMoreEligible(state, series, range)) return;
    // Use the shifted boundary from a prior empty-range response when present,
    // otherwise fall back to the series' current oldest bar.
    const toMs = state.fetchFromMs > 0 ? state.fetchFromMs : getSeriesOldestMs(series);
    if (toMs === 0) return;
    state.loading = true;
    state.lastFetchedBeforeMs = toMs;
    state.fetchFromMs = 0;
    // Read the timeframe from a ref: the chart (and this subscription) persists
    // across TF changes, so the loader must always fetch the *current* TF.
    const timeframe = timeframeRef.current;
    fetchOlderRange(symbol, timeframe, toMs, state, (bars) => {
      // A response that lands after the user switched timeframe belongs to the
      // old view and must never be prepended to the new one.
      if (timeframeRef.current !== timeframe) return;
      onLoaded(bars);
    });
  };
}

// ── Props ────────────────────────────────────────────────────

export interface ChartPanelProps {
  candles: Candle[];
  selectedSymbol: string;
  timeframe: Timeframe;
  isDark: boolean;
  /** Zen mode (61.2): hide the legend, the clock and the risk bar. */
  chromeHidden?: boolean;
  activeIndicators: IndicatorInstance[];
  drawingTool: DrawingTool;
  drawings: DrawingLine[];
  onAddDrawing: (d: DrawingLine) => void;
  onUpdateDrawing?: (d: DrawingLine) => void;
  /** A whole multi-selection moved: one undo entry for the gesture (61.6). */
  onUpdateDrawings?: (ds: DrawingLine[]) => void;
  onRemoveDrawing?: (id: string) => void;
  /** A multi-selection deleted: one undo entry for the gesture. */
  onRemoveDrawings?: (ids: string[]) => void;
  /** Called when a drawing completes/cancels so the parent can disarm the tool. */
  onDrawingComplete?: () => void;
  /** Alt+T/H/F/R keyboard shortcut pressed — arm the given tool. */
  onDrawingToolSelect?: (t: DrawingTool) => void;
  onUndoDrawing?: () => void;
  onRedoDrawing?: () => void;
  /** Snap drawing anchors to candle O/H/L/C — off / weak (near) / strong (always). */
  magnetMode?: MagnetMode;
  /** Keep the drawing tool armed after each placement. */
  stayInDrawingMode?: boolean;
  positions: Position[];
  orders: Order[];
  tick?: { bid: number; ask: number; timestamp: number };
  liveCandle?: {
    open: number;
    high: number;
    low: number;
    close: number;
    volume: number;
    timestamp: number;
  };
  pipDigits: number;
  symbolInfo?: Symbol;
  onModifyPosition?: (
    positionId: string,
    mods: { takeProfit?: number | null; stopLoss?: number | null },
  ) => void;
  replayTradeEvents?: Array<{
    id: string;
    type: "entry" | "exit" | "violation";
    timestamp: string;
    symbolName: string | null;
    side: string | null;
    price: number | null;
    pnl: number | null;
    ruleCode?: string;
  }>;
  activePlugins?: string[];
  /** Toggle a chart plugin (session breaks etc.) — used by the settings dialog. */
  onTogglePlugin?: (id: string) => void;
  /** Account equity — feeds the position tool's $-risk / size readout. */
  accountEquity?: number;
  /** 78.4: the selected lab account when this chart is in the Lab workspace. */
  labAccountId?: string | null;
  /** 78.4: this chart is the Lab workspace chart (no broker surfaces). */
  labWorkspace?: boolean;
  /** Active account — enables the challenge-aware level overlay. */
  accountId?: string | null;
  /** Context-menu quick order at the clicked price (opens the confirm dialog). */
  onQuickOrder?: (side: "BUY" | "SELL", type: "LIMIT" | "STOP", price: number) => void;
  /** Context-menu "Remove N drawings". */
  onClearDrawings?: () => void;
  /** Context-menu "Remove N indicators". */
  onClearIndicators?: () => void;
  /** Legend row actions. */
  onUpdateIndicator?: (
    uid: string,
    patch: Partial<Omit<IndicatorInstance, "uid" | "type">>,
  ) => void;
  onRemoveIndicator?: (uid: string) => void;
  onAddIndicator?: (type: IndicatorType, parentUid?: string) => void;
  onDuplicateIndicator?: (uid: string) => void;
  onReorderIndicator?: (uid: string, move: ZOrderMove) => void;
  /** Indicator whose settings panel is open over the chart. */
  indicatorSettingsUid?: string | null;
  onOpenIndicatorSettings?: (uid: string) => void;
  onCloseIndicatorSettings?: () => void;
  /**
   * Session replay is active — candles are a historical slice, so the
   * staleness watchdog must not treat the old last-bar as a data gap.
   */
  isReplaying?: boolean;
  /** The chart instance and candle series, for a host that syncs charts and
   *  needs each one (61.7). Called once per created chart; the host owns the
   *  subscriptions it installs. */
  onChartReady?: (chart: IChartApi, series: ISeriesApi<"Candlestick">) => void;
  /** Only the primary chart feeds the top-bar camera (61.7). */
  registerSnapshot?: boolean;
  /** A grid cell that cannot store a drawing omits the menu entries that would
   *  claim it did (61.7). */
  drawingsEditable?: boolean;
}

// ── Chart plugin overlays ─────────────────────────────────────────────────────

function getForexSessionColor(utcHour: number): string {
  if (utcHour >= 22 || utcHour < 8) return "rgba(255,200,50,0.04)";
  if (utcHour >= 8 && utcHour < 16) return "rgba(50,200,255,0.04)";
  if (utcHour >= 13) return "rgba(255,80,80,0.04)";
  return "transparent";
}

const forexSessionHighlighter = (date: Time): string =>
  getForexSessionColor(new Date((date as number) * 1000).getUTCHours());

interface PluginBuildCtx {
  isDark: boolean;
  timeframe: Timeframe;
  symbolCategory?: string;
}

const EQUITY_CATEGORY = /stock|equit|share|etf|index|indices/i;

// Session breaks are intraday-only — on daily+ charts every bar is already a
// full session. Equities/indices reset at 09:30 New York (RTH open); forex,
// crypto and everything else reset at 00:00 UTC.
function buildSessionBreaks(ctx: PluginBuildCtx): ISeriesPrimitive<Time> | null {
  const intervalMs = TF_INTERVAL_MS[ctx.timeframe] ?? 60_000;
  if (intervalMs >= 86_400_000) return null;
  return new SessionBreaks({
    color: ctx.isDark ? "rgba(130, 150, 190, 0.5)" : "rgba(90, 110, 150, 0.45)",
    sessionStart: EQUITY_CATEGORY.test(ctx.symbolCategory ?? "") ? "ny-0930" : "utc-midnight",
  });
}

const PLUGIN_FACTORIES: Record<string, (ctx: PluginBuildCtx) => ISeriesPrimitive<Time> | null> = {
  crosshair: ({ isDark }) =>
    new CrosshairHighlightPrimitive({
      color: isDark ? "rgba(255,255,255,0.05)" : "rgba(0,0,0,0.05)",
    }),
  session: () => new SessionHighlighting(forexSessionHighlighter),
  "session-breaks": buildSessionBreaks,
  bands: () => new BandsIndicator(),
  tooltip: () => new TooltipPrimitive({}),
  "delta-tooltip": () => new DeltaTooltipPrimitive({}),
};

function buildPlugin(id: string, ctx: PluginBuildCtx): ISeriesPrimitive<Time> | null {
  return PLUGIN_FACTORIES[id]?.(ctx) ?? null;
}

// Shared OHLCV legend shape — derive the percent change once at the call site
// so the crosshair, candle, and tick paths all produce identical legend objects.
interface OhlcvLegend {
  o: number;
  h: number;
  l: number;
  c: number;
  v: number;
  change: number;
}

function candleToLegend(c: CandlestickData<Time>, volume: number): OhlcvLegend {
  const change = c.open ? ((c.close - c.open) / c.open) * 100 : 0;
  return { o: c.open, h: c.high, l: c.low, c: c.close, v: volume, change };
}

// ── Real-time series update helpers ──────────────────────────────────────────
// Extracted from the live-candle / tick / bid-ask effects so each effect body
// stays under the cognitive-complexity limit. Behaviour is unchanged — these are
// pure relocations that operate on a shared context handed in by the effect.

type Ref<T> = { current: T };
type LiveCandleData = {
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
  timestamp: number;
};
type TickData = { bid: number; ask: number; timestamp: number };

interface RtCtx {
  series: ISeriesApi<"Candlestick">;
  volume: VolumeSeriesPair;
  /** Volume by bar time, read by the crosshair legend (no volume series now). */
  volumeByTime: Ref<Map<number, number>>;
  lastCandle: Ref<CandlestickData<Time> | null>;
  liveCandleTs: Ref<number>;
  legendVol: Ref<number>;
  gapAt: Ref<number>;
  bidLine: Ref<IPriceLine | null>;
  askLine: Ref<IPriceLine | null>;
  midLine: Ref<IPriceLine | null>;
  colors: ChartColors;
  timeframe: Timeframe;
  symbol: string;
  qc: ReturnType<typeof useQueryClient>;
  setLegend: Dispatch<SetStateAction<OhlcvLegend | null>>;
}

function intervalSecOf(tf: Timeframe): number {
  return (TF_INTERVAL_MS[tf] ?? 60_000) / 1000;
}

/**
 * Paint the current bar's volume into the Volume indicator's matching
 * histogram. The opposite-direction series is zeroed so a direction flip does
 * not leave two bars at the same time.
 */
function paintVolumeBar(
  ctx: RtCtx,
  barTime: Time,
  close: number,
  open: number,
  value: number,
): void {
  const { up, down } = ctx.volume;
  if (!up && !down) return;
  const rising = close >= open;
  const target = rising ? up : down;
  const other = rising ? down : up;
  try {
    target?.update({
      time: barTime,
      value,
      color: rising ? ctx.colors.volumeUp : ctx.colors.volumeDown,
    });
    other?.update({ time: barTime, value: 0, color: ctx.colors.volumeDown });
    // The legend reads this map instead of the (removed) built-in series.
    ctx.volumeByTime.current.set(barTime as number, value);
  } catch {
    /* safe to ignore */
  }
}

// Paint the authoritative server volume bar for the current candle.
function paintServerVolume(live: LiveCandleData, barTime: Time, ctx: RtCtx): void {
  if (live.volume == null) return;
  ctx.legendVol.current = live.volume;
  paintVolumeBar(ctx, barTime, live.close, live.open, live.volume);
}

// Primary: server-aggregated CandleUpdate (authoritative OHLCV).
function applyServerCandle(live: LiveCandleData, ctx: RtCtx): void {
  const ts = toUnixSeconds(live.timestamp);
  if (Number.isNaN(ts) || ts <= 0 || !ctx.lastCandle.current) return;
  // A bar from before a symbol/timeframe switch (the store keeps it) must not
  // become the reference for the next tick bucket.
  if (ts < (ctx.lastCandle.current.time as number)) return;
  if (ts - (ctx.lastCandle.current.time as number) > intervalSecOf(ctx.timeframe) * 1.5) {
    requestGapRefetch(ctx.gapAt, ctx.qc, ctx.symbol, ctx.timeframe);
  }
  const bar: CandlestickData<Time> = {
    time: ts as Time,
    open: live.open,
    high: live.high,
    low: live.low,
    close: live.close,
  };
  ctx.lastCandle.current = bar;
  ctx.liveCandleTs.current = toUnixMs(live.timestamp);
  try {
    ctx.series.update(bar);
  } catch {
    /* timestamp older than series — safe to ignore */
  }
  paintServerVolume(live, ts as Time, ctx);
  ctx.setLegend(candleToLegend(bar, live.volume || 0));
}

// Build the tick-smoothed bar for the current bucket (continuation or fresh).
function buildTickBar(
  prev: CandlestickData<Time>,
  isContinuation: boolean,
  bucketTime: Time,
  mid: number,
  ctx: RtCtx,
): CandlestickData<Time> | null {
  if (isContinuation) {
    return {
      time: bucketTime,
      open: prev.open,
      high: Math.max(prev.high, mid),
      low: Math.min(prev.low, mid),
      close: mid,
    };
  }
  if ((bucketTime as number) <= (prev.time as number)) return null;
  if ((bucketTime as number) - (prev.time as number) > intervalSecOf(ctx.timeframe) * 1.5) {
    requestGapRefetch(ctx.gapAt, ctx.qc, ctx.symbol, ctx.timeframe);
  }
  const seedOpen = prev.close;
  return {
    time: bucketTime,
    open: seedOpen,
    high: Math.max(seedOpen, mid),
    low: Math.min(seedOpen, mid),
    close: mid,
  };
}

// A new bucket has no aggregated volume yet — seed it at 0 so a fresh candle
// never inherits the previous bar's full-height volume.
function paintTickVolume(
  bar: CandlestickData<Time>,
  isContinuation: boolean,
  bucketTime: Time,
  ctx: RtCtx,
): void {
  if (!ctx.volume.up && !ctx.volume.down) return;
  if (!isContinuation) ctx.legendVol.current = 0;
  paintVolumeBar(ctx, bucketTime, bar.close, bar.open, ctx.legendVol.current);
}

// Secondary: tick smoothing between server CandleUpdate pulses.
function applyTick(tick: TickData, ctx: RtCtx): void {
  if (!tick.timestamp) return;
  const tickMs = toUnixMs(tick.timestamp);
  if (ctx.liveCandleTs.current && tickMs <= ctx.liveCandleTs.current) return;
  const prev = ctx.lastCandle.current;
  if (!prev) return;
  const mid = (tick.bid + tick.ask) / 2;
  const bucketTime = getCandleBucketTime(tickMs, ctx.timeframe) as Time;
  const isContinuation = prev.time === bucketTime;
  const bar = buildTickBar(prev, isContinuation, bucketTime, mid, ctx);
  if (!bar) return;
  ctx.lastCandle.current = bar;
  try {
    ctx.series.update(bar);
  } catch {
    /* safe to ignore */
  }
  paintTickVolume(bar, isContinuation, bucketTime, ctx);
  ctx.setLegend((prevLegend) => ({
    ...candleToLegend(bar, 0),
    v: isContinuation ? (prevLegend?.v ?? 0) : 0,
  }));
}

function removePriceLineSafe(ref: Ref<IPriceLine | null>, series: ISeriesApi<"Candlestick">): void {
  if (!ref.current) return;
  try {
    series.removePriceLine(ref.current);
  } catch {
    /* ignore */
  }
  ref.current = null;
}

// Move an existing price line in place (applyOptions) or create it — avoids the
// remove+create churn that flickers the chart at tick rate.
function upsertPriceLine(
  ref: Ref<IPriceLine | null>,
  series: ISeriesApi<"Candlestick">,
  enabled: boolean,
  opts: Parameters<ISeriesApi<"Candlestick">["createPriceLine"]>[0],
): void {
  if (!enabled) {
    removePriceLineSafe(ref, series);
    return;
  }
  if (ref.current) {
    try {
      ref.current.applyOptions(opts);
      return;
    } catch {
      ref.current = null;
    }
  }
  ref.current = series.createPriceLine(opts);
}

function applyBidAskLines(
  tick: TickData | undefined,
  prefs: { showBidLine: boolean; showAskLine: boolean },
  ctx: RtCtx,
): void {
  const series = ctx.series;
  if (!tick) {
    removePriceLineSafe(ctx.bidLine, series);
    removePriceLineSafe(ctx.askLine, series);
    removePriceLineSafe(ctx.midLine, series);
    return;
  }
  upsertPriceLine(ctx.bidLine, series, prefs.showBidLine, {
    price: tick.bid,
    color: ctx.colors.bidLine,
    lineWidth: 2,
    lineStyle: LineStyle.Dashed,
    axisLabelVisible: false,
    title: "Bid",
    axisLabelColor: ctx.colors.bidLabelBg,
    axisLabelTextColor: TOKENS.ink,
  });
  upsertPriceLine(ctx.askLine, series, prefs.showAskLine, {
    price: tick.ask,
    color: ctx.colors.askLine,
    lineWidth: 2,
    lineStyle: LineStyle.Dashed,
    axisLabelVisible: false,
    title: "Ask",
    axisLabelColor: ctx.colors.askLabelBg,
    axisLabelTextColor: TOKENS.ink,
  });
  // Mid line only when both bid+ask are hidden — otherwise it overlaps them.
  upsertPriceLine(ctx.midLine, series, !prefs.showBidLine && !prefs.showAskLine, {
    price: (tick.bid + tick.ask) / 2,
    color: TOKENS.overlayLine,
    lineWidth: 1,
    lineStyle: LineStyle.Dashed,
    axisLabelVisible: false,
    title: "",
    axisLabelColor: MID_LABEL_BG,
    axisLabelTextColor: TOKENS.ink,
  });
}

/**
 * The quote plates the axis shows: bid/ask when drawn, the mid when both are
 * hidden. Their order does not matter; the stack sorts them by price.
 */
function quotePlates(
  tick: TickData | undefined,
  prefs: { showBidLine: boolean; showAskLine: boolean },
  colors: { bid: string; ask: string },
  digits: number,
): PricePlate[] {
  if (!tick) return [];
  if (!prefs.showBidLine && !prefs.showAskLine) {
    const mid = (tick.bid + tick.ask) / 2;
    return [{ price: mid, color: MID_LABEL_BG, text: mid.toFixed(digits) }];
  }
  const plates: PricePlate[] = [];
  if (prefs.showBidLine) {
    plates.push({ price: tick.bid, color: colors.bid, text: tick.bid.toFixed(digits) });
  }
  if (prefs.showAskLine) {
    plates.push({ price: tick.ask, color: colors.ask, text: tick.ask.toFixed(digits) });
  }
  return plates;
}

function detachPlugins(series: ISeriesApi<"Candlestick">, list: ISeriesPrimitive<Time>[]): void {
  for (const p of list) {
    try {
      series.detachPrimitive(p);
    } catch {
      /* stale ref */
    }
  }
}

function attachPlugins(
  series: ISeriesApi<"Candlestick">,
  ids: string[],
  ctx: PluginBuildCtx,
  list: ISeriesPrimitive<Time>[],
): void {
  for (const id of ids) {
    const p = buildPlugin(id, ctx);
    if (p) {
      try {
        series.attachPrimitive(p);
        list.push(p);
      } catch {
        /* ignore */
      }
    }
  }
}

// ── Server-data (setData) helpers ────────────────────────────────────────────
// Extracted from the historical-fetch / periodic-sync effect so its body stays
// under the complexity limit. Pure relocations — behaviour is unchanged.

function liveBarFrom(live: LiveCandleData): CandlestickData<Time> | null {
  const ts = toUnixSeconds(live.timestamp);
  if (Number.isNaN(ts) || ts <= 0) return null;
  return { time: ts as Time, open: live.open, high: live.high, low: live.low, close: live.close };
}

function legendFromSeries(
  chartData: CandlestickData<Time>[],
  volumeData: HistogramData<Time>[],
): OhlcvLegend | null {
  const last = chartData[chartData.length - 1];
  if (!last) return null;
  const vol = volumeData.length > 0 ? (volumeData[volumeData.length - 1]?.value ?? 0) : 0;
  return candleToLegend(last, vol);
}

function scrollOrFit(chart: IChartApi | null, barCount: number): void {
  const ts = chart?.timeScale();
  if (!ts) return;
  if (barCount > 150) ts.scrollToPosition(8, false);
  else ts.fitContent();
}

// Re-apply the latest live bar after a periodic refetch (viewport preserved).
function reapplyLive(live: LiveCandleData | undefined, ctx: RtCtx): void {
  if (!live) return;
  const bar = liveBarFrom(live);
  if (!bar) return;
  const previous = ctx.lastCandle.current?.time;
  if (previous != null && (bar.time as number) < (previous as number)) return;
  try {
    ctx.series.update(bar);
  } catch {
    /* safe to ignore */
  }
  // Only a bar the series accepted may seed the next bucket.
  ctx.lastCandle.current = bar;
}

// Replay the buffered live candle immediately after history is painted so the
// last bar isn't stuck at the final historical close until the next tick.
function replayBufferedLive(
  buffered: LiveCandleData | undefined,
  chartData: CandlestickData<Time>[],
  ctx: RtCtx,
): void {
  if (!buffered) return;
  const liveTs = toUnixSeconds(buffered.timestamp);
  const lastHistBarSec = (chartData[chartData.length - 1]?.time as number) ?? 0;
  if (Number.isNaN(liveTs) || liveTs <= 0 || liveTs < lastHistBarSec) return;
  const liveBar = liveBarFrom(buffered);
  if (!liveBar) return;
  try {
    ctx.series.update(liveBar);
    ctx.lastCandle.current = liveBar;
    ctx.liveCandleTs.current = toUnixMs(buffered.timestamp);
  } catch {
    /* safe to ignore — timestamp may be older than series */
  }
}

// If the freshest bar is >2 intervals stale, schedule one delayed refetch to
// close the gap before any live CandleUpdate paints over it. Throttled to 3 s.
function scheduleStaleRefetch(
  chartData: CandlestickData<Time>[],
  ctx: RtCtx,
): (() => void) | undefined {
  const lastBarSec = (chartData[chartData.length - 1]?.time as number) ?? 0;
  const nowSec = Math.floor(Date.now() / 1000);
  if (lastBarSec <= 0 || nowSec - lastBarSec <= intervalSecOf(ctx.timeframe) * 2) return undefined;
  const now = Date.now();
  if (now - ctx.gapAt.current <= 3_000) return undefined;
  ctx.gapAt.current = now;
  const { symbol, timeframe, qc } = ctx;
  const timer = window.setTimeout(() => {
    qc.invalidateQueries({ queryKey: queryKeys.market.candles(symbol, timeframe) });
  }, 1_500);
  return () => window.clearTimeout(timer);
}

// ── Position / order overlay helpers ─────────────────────────────────────────

type SlTpField = "takeProfit" | "stopLoss";
interface SlTpEntry {
  line: IPriceLine;
  price: number;
  positionId: string;
  field: SlTpField;
  side: string;
  entryPrice: number;
  quantity: number;
}
type SlTpMap = Map<string, SlTpEntry>;
interface OverlayOpts {
  symbol: string;
  colors: ChartColors;
  contractSize: number;
}

function clearPriceLines(series: ISeriesApi<"Candlestick">, list: IPriceLine[]): void {
  for (const pl of list) {
    try {
      series.removePriceLine(pl);
    } catch {
      /* ignore */
    }
  }
}

// One SL or TP line for a position, registered in the drag-to-edit map.
function addSlTpLine(
  series: ISeriesApi<"Candlestick">,
  pos: Position,
  field: SlTpField,
  price: number,
  pnl: number,
  out: IPriceLine[],
  map: SlTpMap,
  colors: ChartColors,
): void {
  const isTp = field === "takeProfit";
  const line = series.createPriceLine({
    price,
    color: isTp ? colors.tpLine : colors.slLine,
    lineWidth: 2,
    lineStyle: LineStyle.Dashed,
    axisLabelVisible: true,
    title: `${isTp ? "TP" : "SL"}  ${pnl >= 0 ? "+" : ""}$${pnl.toFixed(2)}`,
  });
  out.push(line);
  map.set(`${pos.id}:${isTp ? "tp" : "sl"}`, {
    line,
    price,
    positionId: pos.id,
    field,
    side: pos.side,
    entryPrice: pos.entryPrice,
    quantity: pos.quantity,
  });
}

function addPositionOverlay(
  series: ISeriesApi<"Candlestick">,
  pos: Position,
  opts: OverlayOpts,
  out: IPriceLine[],
  map: SlTpMap,
): void {
  if (pos.symbolName !== opts.symbol || !Number.isFinite(pos.entryPrice)) return;
  out.push(
    series.createPriceLine({
      price: pos.entryPrice,
      color: pos.side === "LONG" ? opts.colors.up : opts.colors.down,
      lineWidth: 1,
      lineStyle: LineStyle.Dotted,
      axisLabelVisible: true,
      title: `${pos.side === "LONG" ? "buy" : "sell"} ${pos.quantity.toFixed(2)}`,
    }),
  );
  const direction = pos.side === "LONG" ? 1 : -1;
  const pnlAt = (target: number) =>
    parseFloat(
      ((target - pos.entryPrice) * direction * pos.quantity * opts.contractSize).toFixed(2),
    );
  if (typeof pos.takeProfit === "number" && Number.isFinite(pos.takeProfit)) {
    addSlTpLine(
      series,
      pos,
      "takeProfit",
      pos.takeProfit,
      pnlAt(pos.takeProfit),
      out,
      map,
      opts.colors,
    );
  }
  if (typeof pos.stopLoss === "number" && Number.isFinite(pos.stopLoss)) {
    addSlTpLine(series, pos, "stopLoss", pos.stopLoss, pnlAt(pos.stopLoss), out, map, opts.colors);
  }
}

function addOrderOverlay(
  series: ISeriesApi<"Candlestick">,
  ord: Order,
  symbol: string,
  orderColor: string,
  out: IPriceLine[],
): void {
  if (
    ord.symbolName !== symbol ||
    ord.status !== "PENDING" ||
    !Number.isFinite(ord.price as number)
  ) {
    return;
  }
  out.push(
    series.createPriceLine({
      price: ord.price as number,
      color: orderColor,
      lineWidth: 1,
      lineStyle: LineStyle.Dashed,
      axisLabelVisible: true,
      title: `[P] ${ord.side} ${ord.type} ${ord.quantity}`,
    }),
  );
}

// ── Chart interaction handlers ───────────────────────────────────────────────

// Crosshair left the series — restore the legend to the latest live bar exactly
// once so it doesn't stay frozen on the last hovered candle.
function restoreLegendOnLeave(
  restored: Ref<boolean>,
  lastCandle: Ref<CandlestickData<Time> | null>,
  legendVol: Ref<number>,
  setLegend: Dispatch<SetStateAction<OhlcvLegend | null>>,
): void {
  if (!restored.current && lastCandle.current) {
    setLegend(candleToLegend(lastCandle.current, legendVol.current));
  }
  restored.current = true;
}

// ── Replay trade-event marker helpers ────────────────────────────────────────

type ReplayTradeEvent = NonNullable<ChartPanelProps["replayTradeEvents"]>[number];

function entryMarker(ev: ReplayTradeEvent, time: Time): SeriesMarker<Time> {
  const isBuy = ev.side === "BUY";
  return {
    time,
    position: isBuy ? "belowBar" : "aboveBar",
    color: isBuy ? TOKENS.chartLong : TOKENS.chartShort,
    shape: isBuy ? "arrowUp" : "arrowDown",
    text: isBuy ? "B" : "S",
  };
}

function exitMarker(ev: ReplayTradeEvent, time: Time): SeriesMarker<Time> {
  const profit = ev.pnl != null && ev.pnl >= 0;
  const text = ev.pnl != null ? `${ev.pnl >= 0 ? "+" : ""}$${Math.abs(ev.pnl).toFixed(0)}` : "Exit";
  return {
    time,
    position: profit ? "aboveBar" : "belowBar",
    color: profit ? TOKENS.up : TOKENS.down,
    shape: "circle",
    text,
  };
}

function buildReplayMarker(ev: ReplayTradeEvent, timeframe: Timeframe): SeriesMarker<Time> | null {
  const evMs = new Date(ev.timestamp).getTime();
  if (Number.isNaN(evMs)) return null;
  const time = getCandleBucketTime(evMs, timeframe) as Time;
  if (ev.type === "entry") return entryMarker(ev, time);
  if (ev.type === "exit") return exitMarker(ev, time);
  return {
    time,
    position: "aboveBar",
    color: TOKENS.alertLine,
    shape: "square",
    text: ev.ruleCode ?? "Rule",
  };
}

// ── HUD presentational sub-components ────────────────────────────────────────
// Extracted so the legend's per-value colour ternaries live here instead of
// inflating the ChartPanel render function's cognitive complexity.

function OhlcvCell({
  label,
  value,
  digits,
  up,
  bold,
}: {
  label: string;
  value: number;
  digits: number;
  up: boolean;
  bold?: boolean;
}) {
  return (
    <>
      <span className="text-muted-foreground/70">{label}</span>
      <span
        className={cn(
          up ? "text-[hsl(var(--buy))]" : "text-[hsl(var(--sell))]",
          bold ? "font-semibold" : "font-medium",
        )}
      >
        {value.toFixed(digits)}
      </span>
    </>
  );
}

function OhlcvLegendRow({ legend, pipDigits }: { legend: OhlcvLegend; pipDigits: number }) {
  const up = legend.c >= legend.o;
  return (
    <>
      <OhlcvCell label="O" value={legend.o} digits={pipDigits} up={up} />
      <OhlcvCell label="H" value={legend.h} digits={pipDigits} up={up} />
      <OhlcvCell label="L" value={legend.l} digits={pipDigits} up={up} />
      <OhlcvCell label="C" value={legend.c} digits={pipDigits} up={up} bold />
      <span
        data-testid="ohlc-change"
        className={cn(
          "font-semibold",
          legend.change >= 0 ? "text-[hsl(var(--buy))]" : "text-[hsl(var(--sell))]",
        )}
      >
        {legend.change >= 0 ? "+" : ""}
        {legend.change.toFixed(2)}%
      </span>
      {legend.v > 0 && (
        <>
          <span className="text-muted-foreground/70">V</span>
          <span className="text-foreground/60">{legend.v.toLocaleString()}</span>
        </>
      )}
    </>
  );
}

function BidAskRow({ tick, pipDigits }: { tick: TickData; pipDigits: number }) {
  // A tick with no price is not a price of zero (28.4).
  const live = Number.isFinite(tick.bid) && Number.isFinite(tick.ask) && tick.bid > 0 && tick.ask > 0;
  const spread = live ? spreadInPips(tick.bid, tick.ask, pipDigits).toFixed(1) : "—";
  return (
    <div className="flex items-center gap-2 text-xs font-mono">
      <span className="text-muted-foreground/50">Bid</span>
      <span className="text-[hsl(var(--buy))] opacity-80">
        {live ? tick.bid.toFixed(pipDigits) : "—"}
      </span>
      <span className="text-muted-foreground/50">Ask</span>
      <span className="text-[hsl(var(--sell))] opacity-80">
        {live ? tick.ask.toFixed(pipDigits) : "—"}
      </span>
      <span className="text-muted-foreground/50">Spread</span>
      <span className="text-foreground/50">{spread}</span>
    </div>
  );
}

// Symbol / timeframe / OHLCV / countdown header in the chart's top-left corner.
// Extracted so the visibility branching doesn't inflate ChartPanel's CC.
export function ChartLegendHeader({
  selectedSymbol,
  timeframe,
  legend,
  countdown,
  tick,
  pipDigits,
  showOhlcLegend,
  showCountdown,
  news,
}: {
  selectedSymbol: string;
  timeframe: Timeframe;
  legend: OhlcvLegend | null;
  countdown: string;
  tick?: TickData;
  pipDigits: number;
  showOhlcLegend: boolean;
  showCountdown: boolean;
  /** News settings button, docked here so it never covers bar timestamps. */
  news?: { enabled: boolean; onClick: () => void };
}) {
  return (
    <div className="absolute top-2 left-3 z-10 pointer-events-none select-none" data-chart-legend-header>
      <div className="flex items-center gap-2 text-xs font-mono leading-none mb-1">
        <span className="text-foreground font-bold text-[13px] tracking-tight">
          {selectedSymbol}
        </span>
        <span className="text-muted-foreground font-medium">
          {timeframeMeta(timeframe).label}
        </span>
        {legend && showOhlcLegend && <OhlcvLegendRow legend={legend} pipDigits={pipDigits} />}
        {countdown && showCountdown && (
          <span className="text-muted-foreground/60 flex items-center gap-0.5">
            <Clock className="h-2.5 w-2.5 opacity-50" />
            {countdown}
          </span>
        )}
        {news && (
          <button
            type="button"
            onClick={news.onClick}
            title="News overlay settings"
            aria-label="News settings"
            className={cn(
              "pointer-events-auto flex min-h-6 items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium transition-colors",
              news.enabled
                ? "bg-red-500/15 text-red-400 hover:bg-red-500/25"
                : "text-muted-foreground hover:bg-secondary hover:text-foreground",
            )}
          >
            <Newspaper className="icon-xs" />
            News
            <Settings2 className="h-2.5 w-2.5 opacity-60" />
          </button>
        )}
      </div>
      {/* Secondary info row: Bid / Ask / Spread */}
      {tick && <BidAskRow tick={tick} pipDigits={pipDigits} />}
    </div>
  );
}

// Floating toolbar / settings dialog for the currently selected drawing.
// Extracted so the selection branching doesn't inflate ChartPanel's CC.
function DrawingOverlays({
  drawing,
  showSettings,
  currentTf,
  symbol,
  onUpdate,
  onClone,
  onRemove,
  onOpenSettings,
  onCloseSettings,
  onUseAsTrade,
  onFillNow,
}: {
  drawing: DrawingLine | null;
  showSettings: boolean;
  currentTf: string;
  symbol?: string;
  onUpdate: (d: DrawingLine) => void;
  onClone: () => void;
  onRemove: () => void;
  onOpenSettings: () => void;
  onCloseSettings: () => void;
  onUseAsTrade?: () => void;
  onFillNow?: () => void;
}) {
  if (!drawing) return null;
  if (showSettings) {
    return (
      <DrawingSettingsDialog
        drawing={drawing}
        currentTf={currentTf}
        symbol={symbol}
        onUpdate={onUpdate}
        onRemove={onRemove}
        onClose={onCloseSettings}
      />
    );
  }
  return (
    <DrawingFloatingToolbar
      drawing={drawing}
      onUpdate={onUpdate}
      onClone={onClone}
      onRemove={onRemove}
      onOpenSettings={onOpenSettings}
      onUseAsTrade={onUseAsTrade}
      onFillNow={onFillNow}
    />
  );
}

// Object-tree toggle button + panel. Extracted so the open/close branching
// doesn't inflate ChartPanel's cognitive complexity.
function ObjectTreeOverlay({
  drawings,
  selectedIds,
  pipDigits,
  currentTf,
  open,
  onToggle,
  onSelect,
  onUpdate,
  onRemove,
  onReorder,
}: {
  drawings: DrawingLine[];
  selectedIds: string[];
  pipDigits: number;
  currentTf: string;
  open: boolean;
  onToggle: () => void;
  onSelect: (d: DrawingLine) => void;
  onUpdate: (d: DrawingLine) => void;
  onRemove: (id: string) => void;
  onReorder: (d: DrawingLine, dir: "front" | "back") => void;
}) {
  if (drawings.length === 0) return null;
  return (
    <>
      <button
        type="button"
        title="Object tree (drawings)"
        onClick={onToggle}
        className={cn(
          "absolute bottom-2 left-2 z-10 p-1.5 rounded border border-outline bg-card/90 shadow",
          open ? "text-primary" : "text-muted-foreground hover:text-foreground",
        )}
      >
        <ListTree className="icon-sm" />
      </button>
      {open && (
        <Suspense fallback={null}>
          <ObjectTreePanel
            drawings={drawings}
            selectedIds={selectedIds}
            pipDigits={pipDigits}
            currentTf={currentTf}
            onSelect={onSelect}
            onUpdate={onUpdate}
            onRemove={onRemove}
            onReorder={onReorder}
            onClose={onToggle}
          />
        </Suspense>
      )}
    </>
  );
}

// ═══════════════════════════════════════════════════════════
// CHART PANEL (lightweight-charts)
// ═══════════════════════════════════════════════════════════

// Mid-price plate, used when bid and ask lines are both hidden.
const MID_LABEL_BG = TOKENS.midLabelBackground;

/** Another surface (the alerts panel) asks for the chart settings dialog. */
export { OPEN_CHART_SETTINGS } from "./settings-event.ts";

export function ChartPanel({
  candles,
  selectedSymbol,
  timeframe,
  isDark,
  chromeHidden = false,
  activeIndicators,
  drawingTool,
  drawings,
  onAddDrawing,
  onUpdateDrawing,
  onUpdateDrawings,
  onRemoveDrawing,
  onRemoveDrawings,
  onDrawingComplete,
  onDrawingToolSelect,
  onUndoDrawing,
  onRedoDrawing,
  magnetMode = "none",
  stayInDrawingMode = false,
  positions,
  orders,
  tick,
  liveCandle,
  pipDigits,
  symbolInfo,
  onModifyPosition,
  replayTradeEvents,
  activePlugins = [],
  onTogglePlugin,
  accountEquity = 0,
  labAccountId,
  labWorkspace = false,
  accountId,
  onQuickOrder,
  onClearDrawings,
  onClearIndicators,
  onUpdateIndicator,
  onRemoveIndicator,
  onAddIndicator,
  onDuplicateIndicator,
  onReorderIndicator,
  indicatorSettingsUid = null,
  onOpenIndicatorSettings,
  onCloseIndicatorSettings,
  isReplaying = false,
  onChartReady,
  registerSnapshot = true,
  drawingsEditable = true,
}: ChartPanelProps) {
  const queryClient = useQueryClient();
  const lastGapRefetchAtRef = useRef<number>(0);
  const containerRef = useRef<HTMLDivElement>(null);
  const chartRef = useRef<IChartApi | null>(null);
  const candleSeriesRef = useRef<ISeriesApi<"Candlestick"> | null>(null);
  // The tick formatter is installed at chart creation but must read the live
  // step preference, so the step lives in a ref. The crosshair reads the zone
  // the same way, because the library caches its localization options.
  const axisStepRef = useRef(0);
  const timezoneRef = useRef("UTC");

  // Scroll-triggered historical extension — older bars prepended as the user
  // scrolls left past what the initial deep-fetch already loaded.
  const [historicalExtra, setHistoricalExtra] = useState<{ view: string; bars: Candle[] }>({
    view: `${selectedSymbol}:${timeframe}`,
    bars: [],
  });
  const loadMoreRef = useRef<LoadMoreState>({
    loading: false,
    noMoreData: false,
    lastFetchedBeforeMs: 0,
    fetchFromMs: 0,
    emptyWindows: 0,
  });
  const volumeSeriesRef = useRef<VolumeSeriesPair>({ up: null, down: null });
  const compareSeriesRef = useRef<{
    base: ISeriesApi<"Line">;
    compare: ISeriesApi<"Line">;
  } | null>(null);
  const [compareSymbol, setCompareSymbol] = useState("");
  const [compareData, setCompareData] = useState<{ symbol: string; bars: CompareBar[] }>({
    symbol: "",
    bars: [],
  });
  const compareBars = useMemo(
    () => (compareData.symbol === compareSymbol ? compareData.bars : []),
    [compareData, compareSymbol],
  );
  const compareSymbols = useTradingStore((state) => state.symbols);
  /** Volume by bar time, so the crosshair legend needs no volume series. */
  const volumeByTimeRef = useRef<Map<number, number>>(new Map());
  const watermarkRef = useRef<ITextWatermarkPluginApi<Time> | null>(null);
  const replayMarkersRef = useRef<ISeriesMarkersPluginApi<Time> | null>(null);
  // The run report of 56.9: the Lab panel publishes its trades here, and the
  // chart draws them only while its symbol is the run's.
  const [reportTrades, setReportTrades] = useState<{
    symbol: string;
    trades: ReportTrade[];
  }>({ symbol: "", trades: [] });
  const [reportFocus, setReportFocus] = useState(-1);
  /** 78.3: the lab ledger trade shown as a position tool on this chart. */
  const [labTrade, setLabTrade] = useState<LabTradeFocus | null>(null);
  const replayArming = useTradingStore((s) => s.replayArming);
  const replayFollowChart = useTradingStore((s) => s.replayFollowChart);
  const replayRandomRequest = useTradingStore((s) => s.replayRandomRequest);
  const armingRef = useRef(replayArming);
  const [armingX, setArmingX] = useState<number | null>(null);
  /** The snap only exists while armed; a stale x from the last cut never paints. */
  const cutX = replayArming && registerSnapshot ? armingX : null;

  useEffect(() => {
    armingRef.current = replayArming;
    const container = containerRef.current;
    if (container) {
      const armed = replayArming && registerSnapshot;
      container.dataset.replayArmed = armed ? "true" : "false";
      if (armed) {
        container.style.cursor = REPLAY_ARM_CURSOR;
      } else if (container.style.cursor === REPLAY_ARM_CURSOR) {
        container.style.cursor = "";
      }
    }
  }, [replayArming, registerSnapshot]);

  // Escape leaves the cut without starting replay.
  useEffect(() => {
    if (!replayArming || !registerSnapshot) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      useTradingStore.getState().setReplayArming(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [replayArming, registerSnapshot]);
  const priceLineRef = useRef<IPriceLine[]>([]);
  const drawingManagerRef = useRef<DrawingToolsManager | null>(null);
  const tradeLayerRef = useRef<TradeLayer | null>(null);
  // Current timeframe mirrored in a ref so the persistent chart's history
  // loader always fetches the active TF (the chart is no longer recreated on
  // TF change — see the TF-change effect below).
  const timeframeRef = useRef(timeframe);
  const chartPluginsRef = useRef<ISeriesPrimitive<Time>[]>([]);
  const bidLineRef = useRef<IPriceLine | null>(null);
  const askLineRef = useRef<IPriceLine | null>(null);
  const midLineRef = useRef<IPriceLine | null>(null);

  // ── SL/TP drag-to-edit state ──
  const slTpLinesRef = useRef<SlTpMap>(new Map());

  // Increments every time the chart instance is (re)created. Hooks that bind
  // DOM/series listeners (SL/TP drag, challenge levels) depend on this so they
  // re-bind against the live chart — without it they'd capture null refs on
  // mount (the create-effect runs after them) and never attach.
  const [chartEpoch, setChartEpoch] = useState(0);

  // OHLCV legend state
  const [legend, setLegend] = useState<OhlcvLegend | null>(null);
  // Candle countdown state. `countdownText` blanks it for timeframes that have
  // no meaningful countdown instead of the timer effect clearing state.
  const [countdown, setCountdown] = useState("");
  const countdownText = TF_INTERVAL_MS[timeframe] ? countdown : "";
  // The library-drawn plate under the lowest quote label.
  const priceStackRef = useRef<PricePlateStack | null>(null);
  const countdownTextRef = useRef("");

  // True once the legend has been restored to the latest bar after the crosshair
  // left the series — prevents re-setting (and re-rendering) on every off-series
  // mouse move while the cursor sits outside the plotted data.
  const legendRestoredRef = useRef(true);

  const chartPrefs = useChartPreferences();
  // Theme palette with the user's Chart Settings color overrides applied.
  // Everything downstream (chart options, bid/ask lines, position overlays,
  // volume bars) reads from this merged object.
  const colors = useMemo(
    () => mergeChartColors(chartThemeFor(chartPrefs.themeId, isDark).colors, chartPrefs),
    [isDark, chartPrefs],
  );
  useNewsBubbles({
    seriesRef: candleSeriesRef,
    isDark,
    colors,
    symbol: selectedSymbol,
    chartEpoch,
  });

  // Scroll-loaded history is tagged with the view it belongs to, so a symbol
  // or timeframe change drops it during render rather than from a reset effect
  // — stale out-of-range candles can never be mixed into the new view, not even
  // for one frame. The imperative loader state is reset in the same effect that
  // rebuilds the loader (below).
  useEffect(() => {
    // Async so the mutation happens after commit rather than in the body.
    const id = setTimeout(() => {
      loadMoreRef.current = {
        loading: false,
        noMoreData: false,
        lastFetchedBeforeMs: 0,
        fetchFromMs: 0,
        emptyWindows: 0,
      };
      lastGapRefetchAtRef.current = 0;
    }, 0);
    return () => clearTimeout(id);
  }, [selectedSymbol, timeframe]);

  // ── Drawing selection (floating toolbar / settings dialog / object tree) ──
  const [selectedDrawingIds, setSelectedDrawingIds] = useState<string[]>([]);
  const [showDrawingSettings, setShowDrawingSettings] = useState(false);
  const [showObjectTree, setShowObjectTree] = useState(false);
  useEffect(() => {
    const open = () => setShowObjectTree(true);
    window.addEventListener("oc-open-object-tree", open);
    return () => window.removeEventListener("oc-open-object-tree", open);
  }, []);
  const [contextMenu, setContextMenu] = useState<{ id: string; x: number; y: number } | null>(null);

  // ── Chart-wide context menu + settings dialog ──
  // When a right-click lands on a drawing the DrawingToolsManager opens the
  // drawing menu and sets this flag synchronously (native listeners fire before
  // React's delegated onContextMenu), so the chart menu stays closed.
  const drawingMenuOpenedRef = useRef(false);
  const [chartMenu, setChartMenu] = useState<{ x: number; y: number; price: number | null } | null>(
    null,
  );
  const [showChartSettings, setShowChartSettings] = useState(false);
  const [pendingAlertDelete, setPendingAlertDelete] = useState<DrawingDeletePlan | null>(null);
  /** Which section the Settings hub opens on; absent means the remembered one. */
  const [settingsTab, setSettingsTab] = useState<SettingsSection | undefined>(undefined);
  // The alerts panel's gear opens the settings dialog that lives here. The
  // event carries no target, so only the primary chart answers it — a grid
  // would otherwise open one stacked dialog per cell.
  // 80.2: the launcher's Compare action and A/B ratios hand a compare symbol
  // to the primary chart. The chart itself still ignores a compare equal to the
  // selected symbol, and rebases in percent as before.
  useEffect(() => {
    if (!registerSnapshot) return;
    const onCompare = (event: Event) => {
      const detail = (event as CustomEvent<unknown>).detail;
      if (typeof detail === "string" && detail) setCompareSymbol(detail);
    };
    window.addEventListener("oc-compare-symbol", onCompare);
    return () => window.removeEventListener("oc-compare-symbol", onCompare);
  }, [registerSnapshot]);
  useEffect(() => {
    if (!registerSnapshot) return;
    const open = (event: Event) => {
      const detail = (event as CustomEvent<string | undefined>).detail;
      setSettingsTab(detail ? (detail as SettingsSection) : undefined);
      setShowChartSettings(true);
      event.preventDefault();
    };
    window.addEventListener(OPEN_CHART_SETTINGS, open);
    return () => window.removeEventListener(OPEN_CHART_SETTINGS, open);
  }, [registerSnapshot]);
  // The style toolbar / settings dialog only apply to a single selection.
  const selectedDrawing = useMemo(
    () =>
      selectedDrawingIds.length === 1
        ? (drawings.find((d) => d.id === selectedDrawingIds[0]) ?? null)
        : null,
    [drawings, selectedDrawingIds],
  );

  // Drawings actually shown on this chart: not hidden, visible on this
  // timeframe, and — during replay — not anchored past the cursor, so a line
  // drawn before replay cannot reveal a level from the session's future.
  const replayCursor = useTradingStore((s) => s.replayCursorTimestamp);
  const visibleDrawings = useMemo(() => {
    const cutoff = isReplaying && replayCursor != null ? Math.floor(replayCursor / 1000) : null;
    return drawings.filter((d) => {
      if (d.hidden || (d.visibility === "tf" && d.createdTf !== timeframe)) return false;
      if (cutoff == null) return true;
      return (d.time == null || d.time <= cutoff) && (d.time2 == null || d.time2 <= cutoff);
    });
  }, [drawings, timeframe, isReplaying, replayCursor]);

  const removeIds = (ids: string[]) => {
    if (ids.length === 0) return;
    if (onRemoveDrawings) onRemoveDrawings(ids);
    else for (const id of ids) onRemoveDrawing?.(id);
  };

  const requestRemoveDrawing = (id: string) => {
    const plan = planDrawingDelete(drawings, [id]);
    if (plan.armed.length > 0) {
      setPendingAlertDelete(plan);
      return;
    }
    onRemoveDrawing?.(id);
  };

  const requestRemoveDrawings = (ids: string[]) => {
    const plan = planDrawingDelete(drawings, ids);
    if (plan.armed.length > 0) {
      setPendingAlertDelete(plan);
      return;
    }
    removeIds(ids);
  };

  const requestClearDrawings = () => {
    const plan = planDrawingDelete(drawings, null);
    if (plan.armed.length > 0) {
      setPendingAlertDelete(plan);
      return;
    }
    onClearDrawings?.();
  };

  const finishPendingAlertDelete = (detach: boolean) => {
    const pending = pendingAlertDelete;
    setPendingAlertDelete(null);
    if (!pending) return;
    if (!detach) {
      removeIds([...pending.armed.map((drawing) => drawing.id), ...pending.rest]);
      return;
    }
    // Detach: hide the armed drawings but keep them armed with the same ids;
    // every unarmed drawing in the original selection still goes away.
    const updates = pending.armed.map((drawing) => ({
      ...drawing,
      hidden: true,
      detached: true,
      alertEnabled: true,
    }));
    if (updates.length > 0) {
      if (onUpdateDrawings) onUpdateDrawings(updates);
      else for (const drawing of updates) onUpdateDrawing?.(drawing);
    }
    removeIds(pending.rest);
  };

  // Stable refs so the chart-create effect doesn't re-run on every parent render
  // when these props are unstable (e.g. inline onAddDrawing).
  const drawingToolRef = useRef(drawingTool);
  const drawingsRef = useRef(visibleDrawings);
  const magnetRef = useRef(magnetMode);
  const stayInModeRef = useRef(stayInDrawingMode);
  const accountEquityRef = useRef(accountEquity);
  // Read the drawing defaults once per mount. `useRef(getStyleDefaults())`
  // evaluated its argument on every render, i.e. two kv reads per tick for a
  // key that usually does not exist (28.6).
  const [initialStyleDefaults] = useState(getStyleDefaults);
  const styleDefaultsRef = useRef(initialStyleDefaults);
  const onAddDrawingRef = useRef(onAddDrawing);
  const onUpdateDrawingRef = useRef(onUpdateDrawing);
  const onUpdateDrawingsRef = useRef(onUpdateDrawings);
  const requestRemoveDrawingRef = useRef(requestRemoveDrawing);
  const requestRemoveDrawingsRef = useRef(requestRemoveDrawings);
  const onDrawingCompleteRef = useRef(onDrawingComplete);
  const onDrawingToolSelectRef = useRef(onDrawingToolSelect);
  const onUndoDrawingRef = useRef(onUndoDrawing);
  const onRedoDrawingRef = useRef(onRedoDrawing);
  const onChartReadyRef = useRef(onChartReady);
  useEffect(() => {
    drawingToolRef.current = drawingTool;
    drawingManagerRef.current?.setTool(drawingTool);
  }, [drawingTool]);
  useEffect(() => {
    drawingsRef.current = visibleDrawings;
    drawingManagerRef.current?.setDrawings(visibleDrawings);
  }, [visibleDrawings]);
  useEffect(() => {
    magnetRef.current = magnetMode;
    drawingManagerRef.current?.setMagnetMode(magnetMode);
  }, [magnetMode]);
  useEffect(() => {
    accountEquityRef.current = accountEquity;
    drawingManagerRef.current?.setAccountEquity(accountEquity);
  }, [accountEquity]);
  useEffect(() => {
    const refresh = () => {
      styleDefaultsRef.current = getStyleDefaults();
      drawingManagerRef.current?.setStyleDefaults(styleDefaultsRef.current);
    };
    window.addEventListener(DRAWING_STYLES_EVENT, refresh);
    return () => window.removeEventListener(DRAWING_STYLES_EVENT, refresh);
  }, []);
  useEffect(() => {
    stayInModeRef.current = stayInDrawingMode;
    drawingManagerRef.current?.setStayInDrawingMode(stayInDrawingMode);
  }, [stayInDrawingMode]);
  useEffect(() => {
    onAddDrawingRef.current = onAddDrawing;
    onUpdateDrawingRef.current = onUpdateDrawing;
    onUpdateDrawingsRef.current = onUpdateDrawings;
    requestRemoveDrawingRef.current = requestRemoveDrawing;
    requestRemoveDrawingsRef.current = requestRemoveDrawings;
    onDrawingCompleteRef.current = onDrawingComplete;
    onDrawingToolSelectRef.current = onDrawingToolSelect;
    onUndoDrawingRef.current = onUndoDrawing;
    onRedoDrawingRef.current = onRedoDrawing;
    onChartReadyRef.current = onChartReady;
  });

  // Clone the selected drawing, offset 5 bars right so the copy is visible.
  const handleCloneDrawing = useCallback(() => {
    const d = selectedDrawing;
    if (!d) return;
    const offsetSec = ((TF_INTERVAL_MS[timeframe] ?? 60_000) / 1000) * 5;
    onAddDrawing({
      ...d,
      id: uid(),
      time: d.time != null ? d.time + offsetSec : undefined,
      time2: d.time2 != null ? d.time2 + offsetSec : undefined,
    });
  }, [selectedDrawing, timeframe, onAddDrawing]);

  // Z-order: bring to front = above the current max, send to back = below min.
  const handleReorderDrawing = useCallback(
    (d: DrawingLine, dir: "front" | "back") => {
      const zs = drawings.map((x) => x.zIndex ?? 0);
      const zIndex = dir === "front" ? Math.max(...zs, 0) + 1 : Math.min(...zs, 0) - 1;
      onUpdateDrawing?.({ ...d, zIndex });
    },
    [drawings, onUpdateDrawing],
  );

  // Object-tree row click → select on the chart (no-op for drawings that are
  // hidden or scoped off this timeframe, since the manager doesn't know them).
  const handleObjectTreeSelect = useCallback((d: DrawingLine) => {
    drawingManagerRef.current?.setSelection([d.id]);
  }, []);

  // ── Extracted hooks ────────────────────────────────────────
  // Merge scroll-loaded historical extension (older) with the live data (newer).
  // useChartData deduplicates by timestamp, so overlap is safe.
  const allCandles = useMemo(() => {
    // Bars loaded for a different symbol/timeframe are discarded during render,
    // so a view switch can never mix stale out-of-range candles into the chart.
    // Replay has its own session slice; live scroll-extended bars must not leak
    // into it or the chart shows another month instead of the replayed day.
    const extra =
      !isReplaying && historicalExtra.view === `${selectedSymbol}:${timeframe}`
        ? historicalExtra.bars
        : [];
    return extra.length === 0 ? candles : [...extra, ...candles];
  }, [historicalExtra, candles, selectedSymbol, timeframe, isReplaying]);
  const { chartData, volumeData } = useChartData(allCandles, colors);

  // 61.17: the optional compare instrument is fetched for the charted view
  // and rebased in percent from the first visible bar on every pan/zoom.
  useEffect(() => {
    if (!compareSymbol || compareSymbol === selectedSymbol) return;
    let cancelled = false;
    const limit = Math.max(200, Math.min(5000, allCandles.length || 500));
    void api
      .getCandles(compareSymbol, timeframe, limit)
      .then((raw) => {
        if (cancelled) return;
        const sorted = raw
          .map(toCandleRow)
          .filter((c) => !Number.isNaN(c.time as number) && (c.time as number) > 0)
          .sort((a, b) => (a.time as number) - (b.time as number));
        setCompareData({
          symbol: compareSymbol,
          bars: dedupeByTime(sorted).map((row) => ({
            time: row.time as number,
            close: row.close,
          })),
        });
      })
      .catch(() => {
        if (!cancelled) setCompareData({ symbol: compareSymbol, bars: [] });
      });
    return () => {
      cancelled = true;
    };
  }, [compareSymbol, selectedSymbol, timeframe, allCandles.length]);

  useEffect(() => {
    const chart = chartRef.current;
    const candleSeries = candleSeriesRef.current;
    if (!chart || !candleSeries) return;
    if (compareSeriesRef.current) {
      chart.removeSeries(compareSeriesRef.current.compare);
      chart.removeSeries(compareSeriesRef.current.base);
      compareSeriesRef.current = null;
    }
    candleSeries.applyOptions({ visible: true });
    if (
      !compareSymbol ||
      compareSymbol === selectedSymbol ||
      !compareSymbolSupported(chartPrefs.chartType) ||
      chartData.length === 0
    ) {
      return;
    }
    const baseRows: CompareBar[] = chartData.map((row) => ({
      time: row.time as number,
      close: row.close,
    }));
    const percentFormat = {
      type: "custom" as const,
      formatter: (value: number) => `${value.toFixed(2)}%`,
    };
    const base = chart.addSeries(
      LineSeries,
      {
        color: TOKENS.accent,
        lineWidth: 2,
        priceScaleId: "right",
        priceFormat: percentFormat,
        lastValueVisible: true,
        priceLineVisible: false,
      },
      0,
    );
    const compare = chart.addSeries(
      LineSeries,
      {
        color: TOKENS.overlayLine,
        lineWidth: 2,
        priceScaleId: "right",
        priceFormat: percentFormat,
        lastValueVisible: true,
        priceLineVisible: false,
      },
      0,
    );
    candleSeries.applyOptions({ visible: false });
    const update = () => {
      const range = chart.timeScale().getVisibleLogicalRange();
      const start = range ? firstVisibleBaseIndex(range.from, baseRows.length) : 0;
      const fromTime = baseRows[start]?.time ?? baseRows[0]?.time ?? 0;
      const normalized = compareSymbolPercent(baseRows, compareBars, fromTime);
      base.setData(
        normalized.base.map((point) => ({ time: point.time as Time, value: point.percent })),
      );
      compare.setData(
        normalized.compare.map((point) => ({ time: point.time as Time, value: point.percent })),
      );
    };
    update();
    const onRange = () => update();
    chart.timeScale().subscribeVisibleLogicalRangeChange(onRange);
    compareSeriesRef.current = { base, compare };
    return () => {
      chart.timeScale().unsubscribeVisibleLogicalRangeChange(onRange);
      if (compareSeriesRef.current) {
        chart.removeSeries(compareSeriesRef.current.compare);
        chart.removeSeries(compareSeriesRef.current.base);
        compareSeriesRef.current = null;
      }
      candleSeries.applyOptions({ visible: true });
    };
  }, [compareSymbol, compareBars, chartData, selectedSymbol, chartPrefs.chartType, chartEpoch]);

  // The random-bar button lives in the replay HUD, which has no candles; the
  // request counter reaches the chart, which does.
  const lastRandomRequestRef = useRef(replayRandomRequest);
  useEffect(() => {
    if (replayRandomRequest === lastRandomRequestRef.current) return;
    lastRandomRequestRef.current = replayRandomRequest;
    // The request is a store counter, so every mounted chart sees it; only the
    // primary answers, or N cells start N replay sessions.
    if (!registerSnapshot) return;
    const barSec = randomBarTime(allCandles);
    const accountId = useTradingStore.getState().activeAccountId;
    if (barSec != null && accountId) startReplayAtBar(accountId, barSec);
  }, [replayRandomRequest, allCandles, registerSnapshot]);

  const {
    newsConfig,
    setNewsConfig,
    showNewsConfigDialog,
    setShowNewsConfigDialog,
    newsPopup,
    setNewsPopup,
  } = useNewsOverlay(containerRef, chartRef, selectedSymbol, isDark, chartData, chartEpoch);

  const dragPrice = useSlTpDrag(
    containerRef,
    chartRef,
    candleSeriesRef,
    slTpLinesRef,
    drawingTool,
    onModifyPosition,
    pipDigits,
    symbolInfo,
    chartEpoch,
  );

  // ── Challenge-aware rule levels (daily loss / max DD / profit target) ──
  const challengeFlags = useMemo(
    () => ({
      enabled: chartPrefs.challengeOverlay && !!accountId && !isHyperliquidMode(),
      dailyLoss: chartPrefs.challengeDailyLossLine,
      maxDrawdown: chartPrefs.challengeMaxDrawdownLine,
      profitTarget: chartPrefs.challengeProfitTargetLine,
    }),
    [
      chartPrefs.challengeOverlay,
      chartPrefs.challengeDailyLossLine,
      chartPrefs.challengeMaxDrawdownLine,
      chartPrefs.challengeProfitTargetLine,
      accountId,
    ],
  );
  useChallengeLevels({
    accountId,
    selectedSymbol,
    positions,
    tick,
    contractSize: symbolInfo?.contractSize || 100000,
    accountEquity,
    candleSeriesRef,
    flags: challengeFlags,
    chartEpoch,
  });

  // ── Chart context-menu actions ──
  const handleChartContextMenu = useCallback((e: ReactMouseEvent<HTMLDivElement>) => {
    e.preventDefault();
    if (drawingMenuOpenedRef.current) {
      drawingMenuOpenedRef.current = false;
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const raw = candleSeriesRef.current?.coordinateToPrice(e.clientY - rect.top);
    const price = typeof raw === "number" && Number.isFinite(raw) ? raw : null;
    setChartMenu({ x: e.clientX, y: e.clientY, price });
  }, []);

  const handleResetView = useCallback(() => {
    const chart = chartRef.current;
    if (!chart) return;
    chart.timeScale().resetTimeScale();
    chart.priceScale("right").applyOptions({ autoScale: true });
    chart.timeScale().scrollToRealTime();
  }, []);

  const handleCopyPrice = useCallback(
    (price: number) => {
      const text = price.toFixed(pipDigits);
      void navigator.clipboard
        ?.writeText(text)
        .then(() => toast.success("Copied", text))
        .catch(() => toast.error("Copy failed", "Clipboard unavailable"));
    },
    [pipDigits],
  );

  const handleAddAlert = useCallback(
    (price: number) => {
      const rounded = parseFloat(price.toFixed(pipDigits));
      onAddDrawing({
        id: uid(),
        type: "horizontal",
        price: rounded,
        color: TOKENS.accent,
        alertEnabled: true,
        createdTf: timeframe,
      });
      toast.info("Alert set", `${selectedSymbol} at ${rounded}`);
    },
    [onAddDrawing, pipDigits, timeframe, selectedSymbol],
  );

  useEffect(() => {
    const map = new Map<number, number>();
    for (const point of volumeData) map.set(point.time as number, point.value);
    volumeByTimeRef.current = map;
  }, [volumeData]);

  const legendAnchors = useIndicators(
    chartRef,
    candleSeriesRef,
    chartData,
    activeIndicators,
    isDark,
    chartEpoch,
    timeframe,
    volumeData,
    volumeSeriesRef,
  );

  // ── Lab trade click (78.3): jump replay to the entry bar ──
  useEffect(() => {
    const onTrade = (event: Event) => {
      if (!registerSnapshot) return;
      const detail = (event as CustomEvent<LabTradeFocus>).detail;
      if (!detail) return;
      useTradingStore.getState().setSelectedSymbol(detail.symbol);
      setLabTrade(detail);
      useTradingStore.setState({ replayCursorTimestamp: detail.openedAt * 1000 });
    };
    window.addEventListener(LAB_TRADE_EVENT, onTrade);
    return () => window.removeEventListener(LAB_TRADE_EVENT, onTrade);
  }, [registerSnapshot]);

  useEffect(() => {
    const chart = chartRef.current;
    const series = candleSeriesRef.current;
    if (
      !registerSnapshot ||
      !chart ||
      !series ||
      !labTrade ||
      !sameSymbol(labTrade.symbol, selectedSymbol)
    ) {
      return;
    }
    const primitive = new DrawingsPrimitive();
    const intervalMs = TF_INTERVAL_MS[timeframe] ?? 60_000;
    primitive.setIntervalSec(intervalMs / 1000);
    primitive.setDrawings([labTradeDrawing(labTrade)]);
    series.attachPrimitive(primitive);
    const end = labTrade.closedAt ?? labTrade.openedAt + 3_600;
    const pad = Math.max(end - labTrade.openedAt, 3_600);
    try {
      chart.timeScale().setVisibleRange({
        from: (labTrade.openedAt - pad) as Time,
        to: (end + pad) as Time,
      });
    } catch {
      // A chart without matching bars keeps its range; the overlay still draws.
    }
    return () => {
      try {
        series.detachPrimitive(primitive);
      } catch {
        /* chart already removed */
      }
    };
  }, [chartEpoch, labTrade, selectedSymbol, timeframe, registerSnapshot]);

  // ── Run report events (56.9) ───────────────────────────────
  useEffect(() => {
    const onTrades = (event: Event) => {
      const detail = (event as CustomEvent<ReportTradesDetail>).detail;
      setReportTrades({ symbol: detail?.symbol ?? "", trades: detail?.trades ?? [] });
      setReportFocus(-1);
    };
    const onFocus = (event: Event) => {
      setReportFocus((event as CustomEvent<ReportFocusDetail>).detail?.index ?? -1);
    };
    window.addEventListener(REPORT_TRADES_EVENT, onTrades);
    window.addEventListener(REPORT_FOCUS_EVENT, onFocus);
    return () => {
      window.removeEventListener(REPORT_TRADES_EVENT, onTrades);
      window.removeEventListener(REPORT_FOCUS_EVENT, onFocus);
    };
  }, []);

  useEffect(() => {
    const chart = chartRef.current;
    const trade = reportTrades.trades[reportFocus];
    if (!chart || !trade || !sameSymbol(reportTrades.symbol, selectedSymbol)) return;
    const pad = Math.max(trade.closedAt - trade.openedAt, 3_600) * 2;
    chart.timeScale().setVisibleRange({
      from: (trade.openedAt - pad) as Time,
      to: (trade.closedAt + pad) as Time,
    });
  }, [reportFocus, reportTrades, selectedSymbol]);

  // ── Replay trade event markers ─────────────────────────────
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series) return;
    // v5: markers are a series plugin created once, then updated in place.
    replayMarkersRef.current ??= createSeriesMarkers(series, []);
    const markers: SeriesMarker<Time>[] = [];
    for (const ev of replayTradeEvents ?? []) {
      const marker = buildReplayMarker(ev, timeframe);
      if (marker) markers.push(marker);
    }
    // A run may cover bars this chart does not hold; markers outside the
    // loaded data would be ignored (or rejected), so only the overlapping ones
    // are drawn.
    if (sameSymbol(reportTrades.symbol, selectedSymbol)) {
      const first = chartData[0]?.time as number | undefined;
      const last = chartData[chartData.length - 1]?.time as number | undefined;
      for (const trade of reportTrades.trades) {
        if (first == null || last == null) break;
        if (trade.openedAt < first || trade.openedAt > last) continue;
        const long = trade.side === "long";
        markers.push({
          time: trade.openedAt as Time,
          position: long ? "belowBar" : "aboveBar",
          color: long ? TOKENS.chartLong : TOKENS.chartShort,
          shape: long ? "arrowUp" : "arrowDown",
          text: `${long ? "B" : "S"} ${trade.lots}`,
        });
        if (trade.closedAt >= first && trade.closedAt <= last) {
          markers.push({
            time: trade.closedAt as Time,
            position: long ? "aboveBar" : "belowBar",
            color: trade.net >= 0 ? TOKENS.profit : TOKENS.loss,
            shape: "circle",
            text: trade.net.toFixed(2),
          });
        }
      }
    }
    // lightweight-charts requires markers sorted by time ascending
    markers.sort((a, b) => (a.time as number) - (b.time as number));
    replayMarkersRef.current.setMarkers(markers);
    return () => {
      replayMarkersRef.current?.setMarkers([]);
    };
  }, [replayTradeEvents, timeframe, reportTrades, selectedSymbol, chartData]);

  // ── Candle close countdown timer ───────────────────────────
  // Every timeframe counts down; a day or more is printed as `2d 05h`.
  // The text goes to the header and to the price-axis plate the library draws.
  useEffect(() => {
    const intervalMs = TF_INTERVAL_MS[timeframe];
    if (!intervalMs) return;
    const timer = () => {
      const now = Date.now();
      const currentBucketStart = Math.floor(now / intervalMs) * intervalMs;
      const remainingSec = Math.max(0, (currentBucketStart + intervalMs - now) / 1000);
      const text = formatCountdown(remainingSec);
      countdownTextRef.current = text;
      setCountdown(text);
    };
    timer();
    const id = setInterval(timer, 1000);
    return () => clearInterval(id);
  }, [timeframe]);

  // The quote plates and the countdown are price-axis views on the candle
  // series: the library paints them with the other labels on every frame,
  // clips them to the axis and keeps them under (never over) the chart's
  // dialogs. Attach regardless of the countdown preference: the bid/ask plates
  // are drawn there too.
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series) return;
    const stack = new PricePlateStack();
    stack.setCountdown(countdownTextRef.current, chartPrefs.showCountdown && !chromeHidden);
    series.attachPrimitive(stack);
    priceStackRef.current = stack;
    return () => {
      priceStackRef.current = null;
      try {
        series.detachPrimitive(stack);
      } catch {
        /* the chart is already gone */
      }
    };
    // Re-attach when the chart is rebuilt (`chartEpoch`); the live effects
    // below push every later change into the attached instance.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chartEpoch]);

  // Keep the countdown box in sync with its text and visibility.
  useEffect(() => {
    priceStackRef.current?.setCountdown(countdownText, chartPrefs.showCountdown && !chromeHidden);
  }, [countdownText, chartPrefs.showCountdown, chromeHidden, chartEpoch]);

  // ── Create / destroy the chart instance ────────────────────
  useEffect(() => {
    if (!containerRef.current) return;

    const minMove = getMinMove(pipDigits);

    // Paint the same plate the panels use. An explicit chart background wins;
    // otherwise read the resolved app surface, so a browser-level recolor
    // (forced dark, an extension) cannot leave the canvas a different color.
    const themeBackground = chartThemeFor(chartPrefs.themeId, isDark).colors.background;
    const appRoot = document.querySelector<HTMLElement>(".opencharts");
    const appBackground = appRoot ? getComputedStyle(appRoot).backgroundColor : "";
    const chartBackground =
      colors.background.toLowerCase() !== themeBackground.toLowerCase() ||
      !appBackground ||
      appBackground === "rgba(0, 0, 0, 0)"
        ? colors.background
        : appBackground;

    const chart = createChart(containerRef.current, {
      // The crosshair's time tag follows the corner clock's zone.
      localization: {
        timeFormatter: (time: Time) => clockText(Number(time) * 1000, timezoneRef.current),
      },
      layout: {
        // No TradingView attribution logo in the bottom-left corner.
        attributionLogo: false,
        background: {
          type: ColorType.Solid,
          color: chartBackground,
        },
        textColor: colors.text,
        fontFamily: "'JetBrains Mono', 'SF Mono', 'Fira Code', 'Cascadia Code', monospace",
        fontSize: 11,
        // Dragging a pane separator is the library's own gesture: it shows the
        // vertical-resize cursor and writes the pane height. useIndicators reads
        // those heights before every rebuild, so a drag survives a settings
        // edit; only the separator colours need to follow the theme.
        panes: {
          enableResize: true,
          separatorColor: colors.grid,
          separatorHoverColor: colors.crosshair,
        },
      },
      grid: {
        vertLines: { color: colors.grid, style: LineStyle.Dotted },
        horzLines: { color: colors.grid, style: LineStyle.Dotted },
      },
      crosshair: {
        mode: CrosshairMode.Normal,
        vertLine: {
          color: colors.crosshair,
          width: 1,
          style: LineStyle.Dashed,
          labelBackgroundColor: TOKENS.priceLabelBackground,
          labelVisible: true,
        },
        horzLine: {
          color: colors.crosshair,
          width: 1,
          style: LineStyle.Dashed,
          labelBackgroundColor: TOKENS.priceLabelBackground,
          labelVisible: true,
        },
      },
      rightPriceScale: {
        borderColor: colors.grid,
        scaleMargins: { top: 0.08, bottom: 0.08 },
        autoScale: true,
        alignLabels: true,
        borderVisible: true,
        entireTextOnly: false,
        ticksVisible: true,
        minimumWidth: 80,
      },
      timeScale: {
        borderColor: colors.grid,
        timeVisible: true,
        secondsVisible: timeframeMeta(timeframeRef.current).seconds < 60,
        rightOffset: timeframeRef.current === "1m" ? 10 : 6,
        minBarSpacing: 0.5,
        fixLeftEdge: false,
        fixRightEdge: false,
        borderVisible: true,
        // A custom step blanks the library's labels; the primitive draws its
        // own. With no step the library formats exactly as before.
        tickMarkFormatter: (time: Time, type: TickMarkType) =>
          axisStepRef.current > 0
            ? ""
            : defaultTimeAxisLabel(Number(time), type, timezoneRef.current),
      },
      handleScroll: {
        mouseWheel: true,
        pressedMouseMove: true,
        horzTouchDrag: true,
        vertTouchDrag: true,
      },
      handleScale: {
        mouseWheel: true,
        pinch: true,
        axisPressedMouseMove: { time: true, price: true },
        axisDoubleClickReset: { time: true, price: true },
      },
    });

    chartRef.current = chart;

    // v5 moved the watermark out of the chart options into a pane plugin.
    watermarkRef.current = createTextWatermark(chart.panes()[0]!, {
      horzAlign: "center",
      vertAlign: "center",
      lines: [{ text: selectedSymbol, color: colors.watermark, fontSize: 56 }],
    });

    const candleSeries = chart.addSeries(CandlestickSeries, {
      upColor: colors.up,
      downColor: colors.down,
      borderUpColor: colors.borderUp,
      borderDownColor: colors.borderDown,
      wickUpColor: colors.wickUp,
      wickDownColor: colors.wickDown,
      priceFormat: {
        type: "price",
        precision: pipDigits,
        minMove,
      },
      // Hide the candle's own last-value label and default close price-line.
      // Candle close is the mid price ((bid+ask)/2) — with a 1-pip spread that
      // sits half a pip below Ask, so the mid label stacks visually next to
      // the Ask label and rounds to the same 5-decimal string. The explicit
      // Bid/Ask price lines below are the authoritative right-edge prices for
      // trading; the mid label is redundant and creates the "misaligned" look.
      lastValueVisible: false,
      priceLineVisible: false,
      priceLineWidth: 1,
      priceLineColor: "",
      priceLineStyle: LineStyle.Dotted,
    });
    candleSeriesRef.current = candleSeries;

    // Subscribe to crosshair move for OHLCV legend
    chart.subscribeCrosshairMove((param) => {
      if (!param?.time) {
        restoreLegendOnLeave(legendRestoredRef, lastCandleRef, legendVolRef, setLegend);
        if (armingRef.current) setArmingX(null);
        return;
      }
      legendRestoredRef.current = false;
      const data = param.seriesData.get(candleSeries) as CandlestickData<Time> | undefined;
      if (data) {
        const vol = volumeByTimeRef.current.get(param.time as number) ?? 0;
        setLegend(candleToLegend(data, vol));
      }
      // Snap the start line to the bar under the pointer, so zooming and
      // panning keep it on a bar edge instead of floating between them.
      if (armingRef.current && registerSnapshot) {
        const target = param.time;
        setArmingX(
          target == null
            ? null
            : barCenterX(chart.timeScale().timeToCoordinate(target), chart.timeScale().options().barSpacing),
        );
      }
    });

    // Market simulator: while armed, a click on a bar starts replay there.
    chart.subscribeClick((param) => {
      // The arming flag is global; only the primary turns it into a cut, at its
      // own bar. A cell would start a replay of the *terminal's* symbol.
      if (!armingRef.current || !param.time || !registerSnapshot) return;
      const barSec = barTimeToSec(param.time);
      const activeId = useTradingStore.getState().activeAccountId;
      if (barSec == null || !activeId) return;
      startReplayAtBar(activeId, barSec);
      // One cut per arming: the line, dimming and glyph go as replay starts.
      useTradingStore.getState().setReplayArming(false);
    });

    // Handle resize
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        chart.applyOptions({
          width: entry.contentRect.width,
          height: entry.contentRect.height,
        });
      }
    });
    ro.observe(containerRef.current);

    // Interactive drawing layer (place / preview / select / drag / delete) —
    // callbacks go through refs so the create-effect doesn't depend on them.
    const drawingManager = new DrawingToolsManager({
      chart,
      series: candleSeries,
      container: containerRef.current,
      intervalSec: (TF_INTERVAL_MS[timeframeRef.current] ?? 60_000) / 1000,
      timeframe: timeframeRef.current,
      accountEquity: accountEquityRef.current,
      callbacks: {
        onAdd: (d) => onAddDrawingRef.current(d),
        onUpdate: (d) => onUpdateDrawingRef.current?.(d),
        // A host that only wired the single-drawing callbacks still persists a
        // group move: fall back to one call per drawing instead of dropping it.
        onUpdateMany: (ds) => {
          const many = onUpdateDrawingsRef.current;
          if (many) many(ds);
          else for (const d of ds) onUpdateDrawingRef.current?.(d);
        },
        onRemove: (id) => requestRemoveDrawingRef.current(id),
        onRemoveMany: (ids) => requestRemoveDrawingsRef.current(ids),
        onToolFinished: () => onDrawingCompleteRef.current?.(),
        onSelectionChange: (ids) => {
          setSelectedDrawingIds(ids);
          if (registerSnapshot) setActiveSelection(ids);
          setShowDrawingSettings(false);
        },
        onRequestSettings: (id) => {
          setSelectedDrawingIds([id]);
          if (registerSnapshot) setActiveSelection([id]);
          setShowDrawingSettings(true);
        },
        onContextMenu: (id, clientX, clientY) => {
          drawingMenuOpenedRef.current = true;
          setSelectedDrawingIds([id]);
          if (registerSnapshot) setActiveSelection([id]);
          setContextMenu({ id, x: clientX, y: clientY });
        },
        onSelectTool: (t) => onDrawingToolSelectRef.current?.(t),
        onUndo: () => onUndoDrawingRef.current?.(),
        onRedo: () => onRedoDrawingRef.current?.(),
      },
    });
    drawingManager.setDrawings(drawingsRef.current);
    drawingManager.setTool(drawingToolRef.current);
    drawingManager.setMagnetMode(magnetRef.current);
    drawingManager.setStyleDefaults(styleDefaultsRef.current);
    drawingManager.setStayInDrawingMode(stayInModeRef.current);
    drawingManagerRef.current = drawingManager;

    // Magic entry and the open-position lines (44.6/44.7); the layer owns the
    // send wiring, so this panel only mounts it.
    const tradeLayer = attachTradeLayer({
      chart,
      series: candleSeries,
      container: containerRef.current,
      symbol: selectedSymbol,
      lab: labWorkspace,
    });
    tradeLayerRef.current = tradeLayer;

    // Subscribe to time-scale scrolling so we can load older bars when the
    // user scrolls past the leftmost loaded candle (infinite history pattern).
    // `historyLoadCancelled` guards against a stale fetch resolving after a
    // symbol/timeframe/theme change: the cleanup sets it to true before
    // unsubscribing so any in-flight `onLoaded` callback is silently dropped.
    let historyLoadCancelled = false;
    const loadOlder = makeHistoryLoader(
      selectedSymbol,
      timeframeRef,
      candleSeriesRef,
      loadMoreRef,
      (bars) => {
        if (historyLoadCancelled || useTradingStore.getState().isReplaying) return;
        const view = `${selectedSymbol}:${timeframeRef.current}`;
        setHistoricalExtra((prev) =>
          prev.view === view
            ? { view, bars: [...bars, ...prev.bars] }
            : { view, bars: [...bars] },
        );
      },
    );
    const handleRangeChange = (range: LogicalRange | null) => {
      if (useTradingStore.getState().isReplaying) return;
      loadOlder(range);
    };
    chart.timeScale().subscribeVisibleLogicalRangeChange(handleRangeChange);

    // Signal listener-binding hooks that a live chart instance now exists.
    setChartEpoch((e) => e + 1);
    // Called through the ref: the create-effect must not depend on identity.
    onChartReadyRef.current?.(chart, candleSeries);
    // The top-bar camera has no prop path down to this instance.
    if (registerSnapshot) setActiveChart(chart);

    return () => {
      historyLoadCancelled = true;
      chart.timeScale().unsubscribeVisibleLogicalRangeChange(handleRangeChange);
      ro.disconnect();
      tradeLayer.destroy();
      tradeLayerRef.current = null;
      drawingManager.destroy();
      drawingManagerRef.current = null;
      setSelectedDrawingIds([]);
      if (registerSnapshot) setActiveSelection([]);
      setShowDrawingSettings(false);
      chart.remove();
      // Only the chart that registered may clear the registration: with a grid
      // a secondary cell unmounting must not leave the camera with nothing.
      releaseActiveChart(chart);
      chartRef.current = null;
      candleSeriesRef.current = null;
      volumeSeriesRef.current = { up: null, down: null };
      replayMarkersRef.current = null;
      watermarkRef.current = null;
      bidLineRef.current = null;
      askLineRef.current = null;
      midLineRef.current = null;
      chartPluginsRef.current = [];
      // Clear per-chart state so it doesn't bleed into the recreated chart
      // (theme toggle also destroys/recreates the chart instance).
      lastCandleRef.current = null;
      lastLoadKeyRef.current = "";
      legendVolRef.current = 0;
      liveCandleTsRef.current = 0;
      loadMoreRef.current = {
        loading: false,
        noMoreData: false,
        emptyWindows: 0,
        lastFetchedBeforeMs: 0,
        fetchFromMs: 0,
      };
      lastGapRefetchAtRef.current = 0;
    };
  }, [
    isDark,
    pipDigits,
    colors.background,
    colors.text,
    colors.grid,
    colors.crosshair,
    colors.watermark,
    colors.up,
    colors.down,
    colors.borderUp,
    colors.borderDown,
    colors.wickUp,
    colors.wickDown,
    chartPrefs.themeId,
    selectedSymbol,
    registerSnapshot,
    labWorkspace,
  ]); // Re-create on theme / precision / symbol change — NOT timeframe (the
  // chart persists across TF switches so drawings never blink out; the
  // TF-change effect below updates the live state in place, TradingView-style).

  // Update watermark text when symbol changes (visibility comes from settings)
  useEffect(() => {
    watermarkRef.current?.applyOptions({
      visible: chartPrefs.showWatermark,
      horzAlign: "center",
      vertAlign: "center",
      lines: [{ text: selectedSymbol, color: colors.watermark, fontSize: 56 }],
    });
  }, [selectedSymbol, colors.watermark, chartPrefs.showWatermark, chartEpoch]);

  // ── Live appearance settings (no chart recreation) ──
  useEffect(() => {
    // `colors` already carries the user's overrides (mergeChartColors), with
    // borders and wicks resolved back to the body colour when unset.
    const up = colors.up;
    const down = colors.down;
    candleSeriesRef.current?.applyOptions({
      upColor: up,
      downColor: down,
      borderUpColor: colors.borderUp,
      borderDownColor: colors.borderDown,
      wickUpColor: colors.wickUp,
      wickDownColor: colors.wickDown,
      wickVisible: chartPrefs.showWicks,
      borderVisible: chartPrefs.showCandleBorders,
    });
  }, [
    chartPrefs.candleUpColor,
    chartPrefs.candleDownColor,
    chartPrefs.candleBorderUpColor,
    chartPrefs.candleBorderDownColor,
    chartPrefs.candleWickUpColor,
    chartPrefs.candleWickDownColor,
    chartPrefs.showWicks,
    chartPrefs.showCandleBorders,
    colors.up,
    colors.down,
    colors.borderUp,
    colors.borderDown,
    colors.wickUp,
    colors.wickDown,
    chartEpoch,
  ]);

  useEffect(() => {
    chartRef.current?.applyOptions({
      grid: {
        vertLines: { visible: chartPrefs.showGrid },
        horzLines: { visible: chartPrefs.showGrid },
      },
    });
  }, [chartPrefs.showGrid, chartEpoch]);

  // ── Time-axis step ─────────────────────────────────────────
  // The library picks tick marks from the bar spacing, so a fixed minute step
  // is drawn by a primitive and the library's own labels are blanked.
  useEffect(() => {
    const chart = chartRef.current;
    const series = candleSeriesRef.current;
    const step = chartPrefs.timeAxisStepMinutes;
    const timeZone = resolveZone(chartPrefs.timezone);
    axisStepRef.current = step;
    timezoneRef.current = timeZone;
    if (!chart || !series) return;

    const axisLabel = (time: Time, type: TickMarkType) =>
      defaultTimeAxisLabel(Number(time), type, timeZone);
    chart.applyOptions({
      localization: {
        timeFormatter: (time: Time) => clockText(Number(time) * 1000, timeZone),
      },
      timeScale: { tickMarkFormatter: step > 0 ? () => "" : axisLabel },
    });
    if (step <= 0) return;

    const marks = new TimeAxisMarks();
    // Attach first: the primitive reads the chart, which only exists once the
    // series owns it.
    series.attachPrimitive(marks);
    marks.setTextColor(colors.text);
    marks.setTimeZone(timeZone);
    marks.setStepMinutes(step);
    return () => {
      try {
        series.detachPrimitive(marks);
        chart.applyOptions({ timeScale: { tickMarkFormatter: axisLabel } });
      } catch {
        /* the chart is already gone */
      }
    };
  }, [chartEpoch, chartPrefs.timeAxisStepMinutes, chartPrefs.timezone, colors.text]);

  // Timeframe change — the chart instance is NOT recreated (so drawings stay
  // attached); instead we update the persistent chart's options and re-point
  // the drawing manager's interval/createdTf at the new TF in place.
  useEffect(() => {
    timeframeRef.current = timeframe;
    chartRef.current?.applyOptions({
      timeScale: {
        secondsVisible: timeframeMeta(timeframe).seconds < 60,
        rightOffset: timeframe === "1m" ? 10 : 6,
        minBarSpacing: 0.5,
      },
    });
    drawingManagerRef.current?.updateTimeframe(
      timeframe,
      (TF_INTERVAL_MS[timeframe] ?? 60_000) / 1000,
    );
  }, [timeframe]);

  // Follow the replay cursor: keep ten bars of runway after the newest bar,
  // scrolling only once it gets close instead of on every step.
  useEffect(() => {
    // Only during replay: live candles change every tick and would yank a
    // trader who is reviewing history.
    if (!isReplaying || !replayFollowChart || candles.length === 0) return;
    const timeScale = chartRef.current?.timeScale();
    const visible = timeScale?.getVisibleLogicalRange();
    if (!timeScale || !visible) return;
    const lastIndex = candles.length - 1;
    if (!followScrollNeeded(lastIndex, visible.to)) return;
    const next = followRange(lastIndex, visible.from, visible.to);
    if (next) timeScale.setVisibleLogicalRange(next);
  }, [candles, replayFollowChart, isReplaying]);

  // ── Refs for smooth real-time streaming ────────────────
  const lastCandleRef = useRef<CandlestickData<Time> | null>(null);
  const lastLoadKeyRef = useRef<string>("");
  const latestLiveCandleRef = useRef<typeof liveCandle | undefined>(undefined);
  // Authoritative server candle timestamp, normalised to unix MILLISECONDS —
  // used to ignore ticks that pre-date the latest server CandleUpdate (those can
  // pollute H/L after a WS flush delivers a buffered tick *after* its
  // corresponding aggregated candle). Stored in ms so the tick guard compares
  // like-for-like regardless of whether the server emits seconds or ms.
  const liveCandleTsRef = useRef<number>(0);
  // Last known volume — needed to keep the volume bar coloured during tick
  // smoothing without overwriting the value with 0.
  const legendVolRef = useRef<number>(0);

  // Bundle the refs/config the real-time helpers need. Memoised so the live
  // effects can depend on `makeRtCtx` directly — it changes identity exactly when
  // colors / timeframe / symbol / queryClient change, so re-run timing matches
  // listing those values individually (refs and setLegend are stable).
  const makeRtCtx = useCallback(
    (series: ISeriesApi<"Candlestick">): RtCtx => ({
      series,
      volume: volumeSeriesRef.current,
      volumeByTime: volumeByTimeRef,
      lastCandle: lastCandleRef,
      liveCandleTs: liveCandleTsRef,
      legendVol: legendVolRef,
      gapAt: lastGapRefetchAtRef,
      bidLine: bidLineRef,
      askLine: askLineRef,
      midLine: midLineRef,
      colors,
      timeframe,
      symbol: selectedSymbol,
      qc: queryClient,
      setLegend,
    }),
    [colors, timeframe, selectedSymbol, queryClient],
  );

  useEffect(() => {
    tradeLayerRef.current?.setSymbol(selectedSymbol);
  }, [selectedSymbol]);

  useEffect(() => {
    drawingManagerRef.current?.setCandles(allCandles);
  }, [allCandles]);

  useEffect(() => {
    drawingManagerRef.current?.setTickVolume(isTickVolumeSource(symbolInfo?.source));
  }, [symbolInfo?.source]);

  // Keep latest live candle in a ref (avoids stale closure in setData effect)
  useEffect(() => {
    latestLiveCandleRef.current = liveCandle;
  }, [liveCandle]);

  // A new symbol or timeframe invalidates both the painted series and the bar
  // ticks smooth from: leaving either behind paints the previous timeframe's
  // last bar under the new label (28.5). Declared before the setData effect so
  // a switch served from cache clears first and paints in the same commit.
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series) return;
    series.setData([]);
    // Bookkeeping for the chart instance, like the setData effect below.
    // eslint-disable-next-line react-hooks/immutability
    lastCandleRef.current = null;
    // eslint-disable-next-line react-hooks/immutability
    legendVolRef.current = 0;
    // eslint-disable-next-line react-hooks/immutability
    liveCandleTsRef.current = 0;
    latestLiveCandleRef.current = undefined;
    setLegend(null);
  }, [selectedSymbol, timeframe]);

  // Tracks the live/replay switch so the viewport resets onto the new series
  // instead of keeping the old symbol's logical range (80.5).
  const replayViewRef = useRef(isReplaying);

  // Update candle data from server (historical fetch / periodic sync)
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series || chartData.length === 0) return;
    const ctx = makeRtCtx(series);
    const loadKey = `${selectedSymbol}:${timeframe}`;
    const isNewChart = lastLoadKeyRef.current !== loadKey;
    const replayChanged = replayViewRef.current !== isReplaying;
    replayViewRef.current = isReplaying;

    series.setData(chartData);
    // These two refs are bookkeeping for the lightweight-charts instance — the
    // external system this effect synchronises — not render state. The React
    // Compiler rule cannot tell the difference, and restructuring the real-time
    // sync around it would buy nothing but risk.
    // eslint-disable-next-line react-hooks/immutability
    lastCandleRef.current = chartData[chartData.length - 1] ?? null;
    setLegend(legendFromSeries(chartData, volumeData));

    const buffered = latestLiveCandleRef.current;
    if (!isNewChart && !replayChanged) {
      // Periodic refetch — preserve viewport, re-apply latest live data.
      reapplyLive(buffered, ctx);
      return;
    }

    // Entering or leaving replay swaps the whole day's series; fitting avoids
    // keeping the live chart's logical range (and mapping clicks to another
    // month's whitespace).
    scrollOrFit(chartRef.current, chartData.length);
    // eslint-disable-next-line react-hooks/immutability
    lastLoadKeyRef.current = loadKey;
    // eslint-disable-next-line react-hooks/immutability
    liveCandleTsRef.current = 0;
    replayBufferedLive(buffered, chartData, ctx);
    return isNewChart ? scheduleStaleRefetch(chartData, ctx) : undefined;
  }, [chartData, volumeData, selectedSymbol, timeframe, makeRtCtx, chartEpoch, isReplaying]);

  // ── Real-time candle updates ──────────────────────────

  // Primary: server-aggregated CandleUpdate events (OHLCV from candle aggregator).
  // No client-side throttle — the WS layer already batches at ~50ms; throttling
  // again here just adds latency without reducing render work (lightweight-charts
  // batches DOM writes internally and series.update is O(1)). The guard below
  // skips painting until history exists so a live WS candle can't render alone.
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series || !liveCandle || !lastCandleRef.current) return;
    applyServerCandle(liveCandle, makeRtCtx(series));
  }, [liveCandle, makeRtCtx]);

  // Secondary: tick-based smoothing between server CandleUpdate pulses.
  // Server CandleUpdate is authoritative — when it arrives next it will
  // overwrite this tick-merged bar via series.update.
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series || !tick) return;
    applyTick(tick, makeRtCtx(series));
  }, [tick, makeRtCtx]);

  // ── Line-cross price alerts (client-side, in-session) ──────────
  // Fire a toast + beep when the live mid price crosses an alert-enabled
  // horizontal line or trendline. Drawings are read from a ref so this runs
  // only on tick changes.
  const alertMidRef = useRef<number | null>(null);
  const alertFiredRef = useRef<Map<string, number>>(new Map());
  useEffect(() => {
    if (!tick) return;
    // In an ocd build the server fires the alert and sends `{"t":"alert"}`;
    // detecting it here too would double the toast.
    if (!localAlertsEnabled(import.meta.env)) return;
    const mid = (tick.bid + tick.ask) / 2;
    const prev = alertMidRef.current;
    alertMidRef.current = mid;
    if (prev === null) return;
    const nowSec = Math.floor(tick.timestamp / 1000);
    const crossed = detectEvents(drawings, prev, mid, nowSec, alertFiredRef.current);
    for (const event of crossed) {
      const d = event.drawing;
      toast.info(
        "Price alert",
        d.alertMessage ??
          `${selectedSymbol} ${event.condition} your ${d.type} @ ${mid.toFixed(pipDigits)}`,
      );
      playAlertBeep();
    }
  }, [tick, selectedSymbol, pipDigits, drawings]);

  // ── Staleness watchdog ────────────────────────────────────────
  // Guards against the case where CandleUpdates stop arriving entirely
  // (data-provider disconnect, aggregator restart). Both the live-candle and
  // tick effects only run when their props change, so this interval is the
  // only recovery path when neither prop is updating.
  useEffect(() => {
    // Replay shows a historical slice — its last bar is hours or days old by
    // design, so the staleness check would fire a refetch loop. Skip it.
    if (isReplaying) return;
    const intervalSec = (TF_INTERVAL_MS[timeframe] ?? 60_000) / 1000;
    const id = setInterval(() => {
      if (!lastCandleRef.current) return;
      const staleSec = Date.now() / 1000 - (lastCandleRef.current.time as number);
      if (staleSec < intervalSec * 2) return;
      requestGapRefetch(lastGapRefetchAtRef, queryClient, selectedSymbol, timeframe);
    }, 30_000);
    return () => clearInterval(id);
  }, [selectedSymbol, timeframe, queryClient, isReplaying]);

  // ── Chart plugin overlays ──────────────────────────────────
  // Re-runs when active plugins change or the chart is recreated (isDark /
  // symbol / timeframe), so primitives are always attached to the live series.
  const symbolCategory = symbolInfo?.category;
  useEffect(() => {
    if (!candleSeriesRef.current) return;
    const series = candleSeriesRef.current;
    detachPlugins(series, chartPluginsRef.current);
    chartPluginsRef.current = [];
    attachPlugins(
      series,
      activePlugins,
      { isDark, timeframe, symbolCategory },
      chartPluginsRef.current,
    );
  }, [activePlugins, isDark, selectedSymbol, timeframe, symbolCategory, chartEpoch]);

  // ── Live bid/ask price tracking lines ──────────────────────
  // applyBidAskLines moves the existing price lines in-place (applyOptions) or
  // creates them — remove+create would force two full chart redraws per tick.
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series) return;
    const prefs = { showBidLine: chartPrefs.showBidLine, showAskLine: chartPrefs.showAskLine };
    applyBidAskLines(tick, prefs, makeRtCtx(series));
    priceStackRef.current?.setPlates(
      quotePlates(tick, prefs, { bid: colors.bidLabelBg, ask: colors.askLabelBg }, pipDigits),
    );
  }, [
    tick,
    chartPrefs.showBidLine,
    chartPrefs.showAskLine,
    makeRtCtx,
    colors.bidLabelBg,
    colors.askLabelBg,
    pipDigits,
    chartEpoch,
  ]);

  // ── Position/order overlays ────────────────────────────────
  useEffect(() => {
    const series = candleSeriesRef.current;
    if (!series) return;
    const lines = priceLineRef.current;
    clearPriceLines(series, lines);
    priceLineRef.current = [];
    slTpLinesRef.current.clear();
    if (!chartPrefs.overlayPositionsOnChart) return;

    const opts: OverlayOpts = {
      symbol: selectedSymbol,
      colors,
      contractSize: symbolInfo?.contractSize || 100000,
    };
    for (const pos of positions) {
      addPositionOverlay(series, pos, opts, priceLineRef.current, slTpLinesRef.current);
    }
    for (const ord of orders) {
      addOrderOverlay(series, ord, selectedSymbol, colors.orderLine, priceLineRef.current);
    }
  }, [
    positions,
    orders,
    selectedSymbol,
    chartData,
    symbolInfo,
    colors,
    chartPrefs.overlayPositionsOnChart,
    chartEpoch,
  ]);

  return (
    <div className="relative w-full h-full">
      {/* OHLCV Legend Overlay */}
      <ChartLegendHeader
        selectedSymbol={selectedSymbol}
        timeframe={timeframe}
        legend={legend}
        countdown={countdownText}
        tick={tick}
        pipDigits={pipDigits}
        showOhlcLegend={chartPrefs.showOhlcLegend && !chromeHidden}
        showCountdown={chartPrefs.showCountdown && !chromeHidden}
        news={{
          enabled: newsConfig.enabled,
          onClick: () => {
            setShowNewsConfigDialog((v) => !v);
            setNewsPopup(null);
          },
        }}
      />

      {registerSnapshot && (
        <label className="absolute top-2 right-24 z-10 flex items-center gap-1 text-[10px] text-muted-foreground">
          <span className="sr-only">Compare symbol</span>
          <select
            aria-label="Compare symbol"
            data-compare-symbol
            value={compareSymbol}
            onChange={(event) => setCompareSymbol(event.target.value)}
            className="pointer-events-auto max-w-[110px] rounded border border-outline bg-card/90 px-1.5 py-0.5 text-[10px] text-foreground"
          >
            <option value="">Compare…</option>
            {compareSymbols
              .filter((item) => item.name !== selectedSymbol)
              .map((item) => (
                <option key={item.name} value={item.name}>
                  {item.name}
                </option>
              ))}
          </select>
        </label>
      )}

      {chartPrefs.showRiskBar && !chromeHidden && registerSnapshot && (
        <Suspense fallback={null}>
          <TradeRiskBar
            symbol={selectedSymbol}
            lastPrice={tick ? (tick.bid + tick.ask) / 2 : (candles.at(-1)?.close ?? null)}
            symbolInfo={symbolInfo}
            labAccountId={labAccountId}
            labWorkspace={labWorkspace}
          />
        </Suspense>
      )}

      <Suspense fallback={null}>
        <IndicatorLegends
          anchors={legendAnchors}
          instances={activeIndicators}
          timeframe={timeframe}
          chartRef={chartRef}
          candles={allCandles}
          replayCandles={isReplaying ? allCandles : undefined}
          onUpdate={(uidValue, patchValue) => onUpdateIndicator?.(uidValue, patchValue)}
          onRemove={(uidValue) => onRemoveIndicator?.(uidValue)}
          onAdd={(type, parentUid) => onAddIndicator?.(type as IndicatorType, parentUid)}
          onDuplicate={(uidValue) => onDuplicateIndicator?.(uidValue)}
          onReorder={(uidValue, move) => onReorderIndicator?.(uidValue, move)}
          onOpenSettings={onOpenIndicatorSettings}
        />
      </Suspense>

      {(() => {
        const selected = activeIndicators.find((i) => i.uid === indicatorSettingsUid);
        return selected ? (
          <Suspense fallback={null}>
            <IndicatorSettingsPanel
              key={selected.uid}
              instance={selected}
              onUpdate={(patch) => onUpdateIndicator?.(selected.uid, patch)}
              onClose={() => onCloseIndicatorSettings?.()}
            />
          </Suspense>
        ) : null;
      })()}

      {/* Drag-to-edit tooltip */}
      {dragPrice && (
        <div
          className="absolute left-1/2 -translate-x-1/2 z-20 pointer-events-none"
          style={{ top: dragPrice.y - 32 }}
        >
          <div
            className={cn(
              "px-2 py-1 rounded text-[11px] font-mono font-bold shadow-lg border",
              dragPrice.field === "TP"
                ? "bg-success/20 text-success border-outline"
                : "bg-destructive/20 text-destructive border-outline",
            )}
          >
            {dragPrice.field} → {dragPrice.price.toFixed(pipDigits)}
            <span
              className={dragPrice.pnlUsd >= 0 ? "ml-1.5 text-success" : "ml-1.5 text-destructive"}
            >
              {dragPrice.pnlUsd >= 0 ? "+" : ""}${dragPrice.pnlUsd.toFixed(2)}
            </span>
          </div>
        </div>
      )}

      {/* Selected-drawing floating toolbar / settings dialog */}
      <DrawingOverlays
        drawing={selectedDrawing}
        showSettings={showDrawingSettings}
        currentTf={timeframe}
        symbol={selectedSymbol}
        onUpdate={(d) => onUpdateDrawing?.(d)}
        onClone={handleCloneDrawing}
        onRemove={() => selectedDrawing && requestRemoveDrawing(selectedDrawing.id)}
        onOpenSettings={() => setShowDrawingSettings(true)}
        onCloseSettings={() => setShowDrawingSettings(false)}
        onUseAsTrade={
          labAccountId && selectedDrawing?.type === "position"
            ? () => activateLabPosition(selectedDrawing.id, "arm")
            : undefined
        }
        onFillNow={
          labAccountId && selectedDrawing?.type === "position"
            ? () => activateLabPosition(selectedDrawing.id, "fillNow")
            : undefined
        }
      />

      {pendingAlertDelete && pendingAlertDelete.armed[0] && (
        <DeleteAlertChoice
          drawing={pendingAlertDelete.armed[0]}
          onDeleteAlert={() => finishPendingAlertDelete(false)}
          onDetachAlert={() => finishPendingAlertDelete(true)}
          onCancel={() => setPendingAlertDelete(null)}
        />
      )}

      {contextMenu && selectedDrawing && (
        <DrawingContextMenu
          drawing={selectedDrawing}
          x={contextMenu.x}
          y={contextMenu.y}
          onClose={() => setContextMenu(null)}
          onSettings={() => setShowDrawingSettings(true)}
          onDuplicate={handleCloneDrawing}
          onReorder={(dir) => handleReorderDrawing(selectedDrawing, dir)}
          onToggleLock={() =>
            onUpdateDrawing?.({ ...selectedDrawing, locked: !selectedDrawing.locked })
          }
          onToggleAlert={() =>
            onUpdateDrawing?.({ ...selectedDrawing, alertEnabled: !selectedDrawing.alertEnabled })
          }
          onRemove={() => selectedDrawing && requestRemoveDrawing(selectedDrawing.id)}
          onUseAsTrade={
            labAccountId && selectedDrawing.type === "position"
              ? () => activateLabPosition(selectedDrawing.id, "arm")
              : undefined
          }
          onFillNow={
            labAccountId && selectedDrawing.type === "position"
              ? () => activateLabPosition(selectedDrawing.id, "fillNow")
              : undefined
          }
        />
      )}

      {/* Object tree: toggle button + panel listing every drawing on the symbol */}
      <ObjectTreeOverlay
        drawings={drawings}
        selectedIds={selectedDrawingIds}
        pipDigits={pipDigits}
        currentTf={timeframe}
        open={showObjectTree}
        onToggle={() => setShowObjectTree((v) => !v)}
        onSelect={handleObjectTreeSelect}
        onUpdate={(d) => onUpdateDrawing?.(d)}
        onRemove={(id) => requestRemoveDrawing(id)}
        onReorder={handleReorderDrawing}
      />

      {/* News overlay (popup, config dialog, button) */}
      {/* No economic-calendar data source exists for Hyperliquid markets. */}
      {!isHyperliquidMode() && (
        <Suspense fallback={null}>
          <NewsOverlay
            newsConfig={newsConfig}
            setNewsConfig={setNewsConfig}
            showNewsConfigDialog={showNewsConfigDialog}
            setShowNewsConfigDialog={setShowNewsConfigDialog}
            newsPopup={newsPopup}
            setNewsPopup={setNewsPopup}
            isDark={isDark}
            pipDigits={pipDigits}
            containerRef={containerRef}
          />
        </Suspense>
      )}

      {/* Chart-wide right-click menu (TradingView-style) */}
      {chartMenu && (
        <Suspense fallback={null}>
          <ChartContextMenu
          x={chartMenu.x}
          y={chartMenu.y}
          price={chartMenu.price}
          pipDigits={pipDigits}
          symbol={selectedSymbol}
          tick={tick}
          drawingsCount={visibleDrawings.length}
          indicatorsCount={activeIndicators.length}
          onClose={() => setChartMenu(null)}
          onResetView={handleResetView}
          onCopyPrice={handleCopyPrice}
          onAddAlert={drawingsEditable ? handleAddAlert : undefined}
          onQuickOrder={onQuickOrder}
          onOpenObjectTree={() => setShowObjectTree(true)}
          onRemoveAllDrawings={drawingsEditable ? requestClearDrawings : undefined}
          onClearIndicators={onClearIndicators}
          onOpenSettings={() => {
            window.dispatchEvent(
              new CustomEvent(OPEN_CHART_SETTINGS, { detail: "appearance", cancelable: true }),
            );
          }}
          onOpenAbout={() => {
            window.dispatchEvent(
              new CustomEvent(OPEN_CHART_SETTINGS, { detail: "about", cancelable: true }),
            );
          }}
        />
        </Suspense>
      )}

      {showChartSettings && (
        <Suspense fallback={null}>
          <SettingsHub
            open
            initialSection={settingsTab}
            onClose={() => setShowChartSettings(false)}
            prefs={chartPrefs}
            isDark={isDark}
            activePlugins={activePlugins}
            onTogglePlugin={onTogglePlugin}
            onOpenNewsConfig={() => setShowNewsConfigDialog(true)}
            hasAccount={!!accountId}
            selectedSymbol={selectedSymbol}
            timeframe={timeframe}
            journal={{
              symbol: selectedSymbol,
              candles,
              drawings: visibleDrawings,
              indicators: activeIndicators,
            }}
          />
        </Suspense>
      )}

      {/* Chart container — cursor is managed imperatively by DrawingToolsManager */}
      <div
        ref={containerRef}
        className="w-full h-full"
        data-chart-surface
        data-lab-trade={
          labTrade && sameSymbol(labTrade.symbol, selectedSymbol) ? labTrade.id : undefined
        }
        onContextMenu={handleChartContextMenu}
      />

      {/* Corner clock: the zone drives the axis and the crosshair too. */}
      <TimezoneClock
        zoneId={chartPrefs.timezone}
        onZoneChange={(id) => updateChartPreferences({ timezone: id })}
      />

      {/* Replay Mode cut: everything right of the line is dimmed until the
          click that starts replay there. */}
      {cutX != null && (
        <div
          data-replay-dim
          className="pointer-events-none absolute inset-y-0 right-0 z-20 bg-black/35"
          style={{ left: cutX }}
        />
      )}

      {/* Replay Mode start line — thick, full height, snapped to a bar. A
          click on it starts replay at that bar. */}
      {cutX != null && (
        <div
          className="pointer-events-none absolute inset-y-0 z-20 w-1 -translate-x-1/2 rounded bg-red-500/80 shadow-[0_0_0_1px_rgba(255,255,255,0.15)]"
          style={{ left: cutX }}
          data-replay-start-line
        />
      )}

      {/* Left vertical tool rail (TradingView-style grouped flyouts) */}
      <Suspense fallback={null}>
        <DrawingToolRail
          drawingTool={drawingTool}
          onDrawingTool={(t) => onDrawingToolSelect?.(t)}
        />
      </Suspense>
    </div>
  );
}

// ── Local helper: Build chart data (candles + volume) ────────

type CandleRow = CandlestickData<Time> & { volume: number };

// Treat values below 1e12 as seconds, at/above as milliseconds.
function secOrMsToMs(v: number): number {
  return v < 1_000_000_000_000 ? v * 1000 : v;
}

// Normalise a raw candle's timestamp (seconds, ms, or ISO string) to unix seconds.
function candleTimeSec(c: Candle): number {
  let tMs = NaN;
  if (typeof c.time === "number" && c.time > 0) tMs = secOrMsToMs(c.time);
  else if (typeof c.timestamp === "number" && c.timestamp > 0) tMs = secOrMsToMs(c.timestamp);
  else if (typeof c.timestamp === "string") tMs = Date.parse(c.timestamp);
  return Number.isNaN(tMs) ? NaN : Math.floor(tMs / 1000);
}

function toCandleRow(c: Candle): CandleRow {
  return {
    time: candleTimeSec(c) as Time,
    open: Number(c.open),
    high: Number(c.high),
    low: Number(c.low),
    close: Number(c.close),
    volume: Number(c.volume) || 0,
  };
}

// Keep the last row for each timestamp (input must be time-sorted ascending).
function dedupeByTime(sorted: CandleRow[]): CandleRow[] {
  const out: CandleRow[] = [];
  for (let i = 0; i < sorted.length; i++) {
    const cur = sorted[i]!;
    const next = sorted[i + 1];
    if (!next || (cur.time as number) !== (next.time as number)) out.push(cur);
  }
  return out;
}

function useChartData(candles: Candle[], colors: { volumeUp: string; volumeDown: string }) {
  return useMemo(() => {
    const sorted = candles
      .map(toCandleRow)
      .filter((c) => !Number.isNaN(c.time as number) && (c.time as number) > 0)
      .sort((a, b) => (a.time as number) - (b.time as number));
    const deduped = dedupeByTime(sorted);

    const chartData: CandlestickData<Time>[] = deduped.map(({ volume: _v, ...rest }) => rest);
    const volumeData: HistogramData<Time>[] = deduped.map((c) => ({
      time: c.time,
      value: c.volume,
      color: c.close >= c.open ? colors.volumeUp : colors.volumeDown,
    }));

    return { chartData, volumeData };
  }, [candles, colors.volumeUp, colors.volumeDown]);
}

import { useEffect, useState } from "react";
import type { MagnetMode } from "../pages/trading/constants.ts";
import { useAuthStore } from "../services/store.tsx";
import {
  readTraderPrefs as readScopedTraderPrefs,
  writeTraderPrefs as writeScopedTraderPrefs,
} from "./useTraderPreferences.ts";

export interface ChartPreferences {
  showBidLine: boolean;
  showAskLine: boolean;
  /** Bid / ask / spread badges in the top bar. */
  showBidAsk: boolean;
  overlayPositionsOnChart: boolean;
  /** Snap drawing anchors to nearby candle O/H/L/C values. */
  drawingMagnet: boolean;
  /** Magnet mode: off / weak (snap near) / strong (always snap to OHLC). */
  magnetMode: MagnetMode;
  /** Keep the drawing tool armed after each placement. */
  stayInDrawingMode: boolean;
  /** Time-axis label step in minutes; 0 = the library's automatic marks. */
  timeAxisStepMinutes: number;
  /** Clock the axis, crosshair, corner clock and snapshot read: `local`,
   *  `utc`, `exchange` or an IANA id. */
  timezone: string;
  /** Plugin IDs that are currently active (persisted across page loads). */
  activePlugins: string[];
  // ── Appearance (Chart Settings dialog) ──
  /** Theme id from `CHART_THEMES`; empty = follow the app's light/dark mode. */
  themeId: string;
  /** Optional chart style; compare overlay is disabled for `renko`. */
  chartType?: string;
  /** Hex override for up candles; empty string = theme default. */
  candleUpColor: string;
  /** Hex override for down candles; empty string = theme default. */
  candleDownColor: string;
  /** Border and wick overrides; empty falls back to the body colour. */
  candleBorderUpColor: string;
  candleBorderDownColor: string;
  candleWickUpColor: string;
  candleWickDownColor: string;
  // ── Color overrides (Chart Settings → Colors; empty = theme default) ──
  colorBackground: string;
  colorGrid: string;
  colorScaleText: string;
  colorCrosshair: string;
  colorBidLine: string;
  colorAskLine: string;
  colorPositionLong: string;
  colorPositionShort: string;
  colorOrderLine: string;
  colorTpLine: string;
  colorSlLine: string;
  // ── Chart templates ──
  /** Name of the template the chart currently tracks ("" = none). */
  activeChartTemplate: string;
  /** Auto-save settings changes back to the active template. */
  chartTemplateAutosave: boolean;
  showWicks: boolean;
  showCandleBorders: boolean;
  showGrid: boolean;
  showWatermark: boolean;
  showCountdown: boolean;
  showOhlcLegend: boolean;
  // ── Challenge-aware overlays ──
  /** Master switch for rule-derived price lines (daily loss / max DD / target). */
  challengeOverlay: boolean;
  challengeDailyLossLine: boolean;
  challengeMaxDrawdownLine: boolean;
  challengeProfitTargetLine: boolean;
  // ── Economic calendar (46.4) ──
  /** The panel and its data; off means both are hidden. */
  calendarEnabled: boolean;
  /** Bubbles on the chart's time axis (46.5). */
  calendarShowOnChart: boolean;
  /** Currencies to show; empty means "the active symbol's currencies". */
  calendarCurrencies: string[];
  /** Impact levels kept, high first. */
  calendarImpacts: string[];
  // ── Terminal panels (61.2) ──
  /** Region visibility, toggled by the `ui.panel.*` commands and persisted. */
  showHeader: boolean;
  showSidePanel: boolean;
  showBottomPanel: boolean;
  showRiskBar: boolean;
}

type TraderPrefs = Record<string, string>;

const CHART_PREFS_UPDATED_EVENT = "chart-preferences-updated";

const DEFAULT_CHART_PREFS: ChartPreferences = {
  showBidLine: true,
  showAskLine: true,
  showBidAsk: true,
  overlayPositionsOnChart: true,
  drawingMagnet: false,
  magnetMode: "none",
  stayInDrawingMode: false,
  timeAxisStepMinutes: 0,
  timezone: "local",
  activePlugins: [],
  themeId: "",
  candleUpColor: "",
  candleDownColor: "",
  candleBorderUpColor: "",
  candleBorderDownColor: "",
  candleWickUpColor: "",
  candleWickDownColor: "",
  colorBackground: "",
  colorGrid: "",
  colorScaleText: "",
  colorCrosshair: "",
  colorBidLine: "",
  colorAskLine: "",
  colorPositionLong: "",
  colorPositionShort: "",
  colorOrderLine: "",
  colorTpLine: "",
  colorSlLine: "",
  activeChartTemplate: "",
  chartTemplateAutosave: false,
  showWicks: true,
  showCandleBorders: true,
  showGrid: true,
  showWatermark: true,
  showCountdown: true,
  showOhlcLegend: true,
  challengeOverlay: false,
  challengeDailyLossLine: false,
  challengeMaxDrawdownLine: false,
  challengeProfitTargetLine: false,
  calendarEnabled: true,
  calendarShowOnChart: false,
  calendarCurrencies: [],
  calendarImpacts: ["high", "medium", "low", "holiday"],
  showHeader: true,
  showSidePanel: true,
  showBottomPanel: true,
  showRiskBar: true,
};

/** Boolean preference keys read straight through `toBool` with their default. */
const BOOL_PREF_KEYS = [
  "showBidLine",
  "showAskLine",
  "showBidAsk",
  "overlayPositionsOnChart",
  "drawingMagnet",
  "stayInDrawingMode",
  "showWicks",
  "showCandleBorders",
  "showGrid",
  "showWatermark",
  "showCountdown",
  "showOhlcLegend",
  "challengeOverlay",
  "challengeDailyLossLine",
  "challengeMaxDrawdownLine",
  "challengeProfitTargetLine",
  "calendarEnabled",
  "calendarShowOnChart",
  "chartTemplateAutosave",
  "showHeader",
  "showSidePanel",
  "showBottomPanel",
  "showRiskBar",
] as const;

/** String preference keys stored raw (empty string allowed). */
const STRING_PREF_KEYS = [
  "timezone",
  "themeId",
  "candleUpColor",
  "candleDownColor",
  "candleBorderUpColor",
  "candleBorderDownColor",
  "candleWickUpColor",
  "candleWickDownColor",
  "colorBackground",
  "colorGrid",
  "colorScaleText",
  "colorCrosshair",
  "colorBidLine",
  "colorAskLine",
  "colorPositionLong",
  "colorPositionShort",
  "colorOrderLine",
  "colorTpLine",
  "colorSlLine",
  "activeChartTemplate",
] as const;

/**
 * Preference keys captured in a chart template snapshot — appearance, colors
 * and overlay choices. Deliberately excludes input behavior (magnet, stay-in-
 * drawing-mode) and the template bookkeeping keys themselves.
 */
export const TEMPLATE_PREF_KEYS = [
  "showBidLine",
  "showAskLine",
  "showBidAsk",
  "overlayPositionsOnChart",
  "showWicks",
  "showCandleBorders",
  "showGrid",
  "showWatermark",
  "showCountdown",
  "showOhlcLegend",
  "challengeOverlay",
  "challengeDailyLossLine",
  "challengeMaxDrawdownLine",
  "challengeProfitTargetLine",
  "themeId",
  "candleUpColor",
  "candleDownColor",
  "candleBorderUpColor",
  "candleBorderDownColor",
  "candleWickUpColor",
  "candleWickDownColor",
  "colorBackground",
  "colorGrid",
  "colorScaleText",
  "colorCrosshair",
  "colorBidLine",
  "colorAskLine",
  "colorPositionLong",
  "colorPositionShort",
  "colorOrderLine",
  "colorTpLine",
  "colorSlLine",
  "timeAxisStepMinutes",
] as const;

export type TemplatePrefKey = (typeof TEMPLATE_PREF_KEYS)[number];

function toMagnetMode(input: string | undefined): MagnetMode | undefined {
  return input === "weak" || input === "strong" || input === "none" ? input : undefined;
}

function readTraderPrefs(): TraderPrefs {
  const userId = useAuthStore.getState().user?.id;
  return readScopedTraderPrefs(userId);
}

function dispatchChartPrefsUpdated(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new Event(CHART_PREFS_UPDATED_EVENT));
}

function toBool(input: string | undefined, fallback: boolean): boolean {
  if (input == null) return fallback;
  if (input === "true") return true;
  if (input === "false") return false;
  return fallback;
}

function toStringArray(input: string | undefined, fallback: string[]): string[] {
  if (input == null) return fallback;
  try {
    const parsed = JSON.parse(input);
    return Array.isArray(parsed) ? (parsed as string[]) : fallback;
  } catch {
    return fallback;
  }
}

export function getChartPreferencesFromStorage(): ChartPreferences {
  const prefs = readTraderPrefs();
  const result = { ...DEFAULT_CHART_PREFS };
  for (const key of BOOL_PREF_KEYS) {
    result[key] = toBool(prefs[key], DEFAULT_CHART_PREFS[key]);
  }
  for (const key of STRING_PREF_KEYS) {
    result[key] = prefs[key] ?? DEFAULT_CHART_PREFS[key];
  }
  // Migrate the old boolean magnet flag to the tri-state when unset.
  result.magnetMode =
    toMagnetMode(prefs.magnetMode) ?? (toBool(prefs.drawingMagnet, false) ? "weak" : "none");
  result.activePlugins = toStringArray(prefs.activePlugins, DEFAULT_CHART_PREFS.activePlugins);
  result.calendarCurrencies = toStringArray(
    prefs.calendarCurrencies,
    DEFAULT_CHART_PREFS.calendarCurrencies,
  ).map((currency) => currency.trim().toUpperCase());
  result.calendarImpacts = toStringArray(
    prefs.calendarImpacts,
    DEFAULT_CHART_PREFS.calendarImpacts,
  ).filter((impact) => ["low", "medium", "high", "holiday"].includes(impact));
  const step = Number(prefs.timeAxisStepMinutes);
  result.timeAxisStepMinutes = Number.isFinite(step) && step > 0 ? step : 0;
  return result;
}

export function updateChartPreferences(patch: Partial<ChartPreferences>): TraderPrefs {
  const next: TraderPrefs = { ...readTraderPrefs() };
  for (const [key, value] of Object.entries(patch)) {
    if (value == null) continue;
    // Strings store raw; booleans/arrays serialise to "true"/"false"/JSON —
    // the exact formats toBool/toStringArray parse back.
    next[key] = typeof value === "string" ? value : JSON.stringify(value);
  }

  const userId = useAuthStore.getState().user?.id;
  writeScopedTraderPrefs(next, userId);
  dispatchChartPrefsUpdated();
  return next;
}

export function notifyChartPreferencesUpdated(): void {
  dispatchChartPrefsUpdated();
}

export function useChartPreferences(): ChartPreferences {
  const userId = useAuthStore((s) => s.user?.id);
  const [prefs, setPrefs] = useState<ChartPreferences>(() => getChartPreferencesFromStorage());

  useEffect(() => {
    // Switching account must not keep painting the previous user's chart prefs.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setPrefs(getChartPreferencesFromStorage());
    const refresh = () => setPrefs(getChartPreferencesFromStorage());
    window.addEventListener("storage", refresh);
    window.addEventListener(CHART_PREFS_UPDATED_EVENT, refresh);
    return () => {
      window.removeEventListener("storage", refresh);
      window.removeEventListener(CHART_PREFS_UPDATED_EVENT, refresh);
    };
  }, [userId]);

  return prefs;
}

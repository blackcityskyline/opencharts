import type { ChartPreferences } from "../../hooks/useChartPreferences.ts";
import type { TabId } from "./ChartSettingsDialog.tsx";

/** Per-tab "Reset to defaults" payloads. Events tab has none (plugin-driven). */
export const RESET_BY_TAB: Partial<Record<TabId, Partial<ChartPreferences>>> = {
  appearance: {
    themeId: "",
    showWicks: true,
    showCandleBorders: true,
    showBidAsk: true,
    showGrid: true,
    showWatermark: true,
    showCountdown: true,
    showOhlcLegend: true,
    timeAxisStepMinutes: 0,
  },
  colors: {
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
  },
  trading: { showBidLine: true, showAskLine: true, overlayPositionsOnChart: true },
  calendar: {
    calendarEnabled: true,
    calendarShowOnChart: false,
    calendarCurrencies: [],
    calendarImpacts: ["high", "medium", "low", "holiday"],
  },
  challenge: {
    challengeOverlay: true,
    challengeDailyLossLine: true,
    challengeMaxDrawdownLine: true,
    challengeProfitTargetLine: true,
  },
};

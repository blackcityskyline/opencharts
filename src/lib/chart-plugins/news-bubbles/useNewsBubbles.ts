/**
 * Mounts the calendar bubble layer on the chart (docs/ROADMAP.md → 46.5).
 *
 * The layer is off unless Settings → Calendar → "Show on chart" is on. It reads
 * the same store as the panel, filtered to the active symbol's currencies by
 * default, and detaches on every theme/symbol change.
 */

import { useEffect, useMemo, useSyncExternalStore, type RefObject } from "react";
import type { ISeriesApi } from "lightweight-charts";

import { useChartPreferences } from "../../../hooks/useChartPreferences.ts";
import { calendarStore } from "../../../ocd/calendar-store.ts";
import { panelWindow } from "../../../ocd/calendar-view.ts";
import { CALENDAR_IMPACTS } from "../../../ocd/calendar.ts";
import type { ChartColors } from "../../../pages/trading/constants.ts";
import { extractCurrencies } from "../../../pages/trading/utils.ts";
import { resolveZone } from "../../../pages/trading/chart-timezone.ts";
import { NewsBubbles } from "./primitive.ts";

export interface UseNewsBubblesOptions {
  seriesRef: RefObject<ISeriesApi<"Candlestick"> | null>;
  isDark: boolean;
  colors: ChartColors;
  symbol: string;
  /** Bumped when the chart (and its series) is recreated. */
  chartEpoch?: number;
}

export function useNewsBubbles({
  seriesRef,
  isDark,
  colors,
  symbol,
  chartEpoch = 0,
}: UseNewsBubblesOptions): void {
  const prefs = useChartPreferences();
  const enabled = prefs.calendarEnabled && prefs.calendarShowOnChart;
  const state = useSyncExternalStore(calendarStore.subscribe, calendarStore.getSnapshot);
  const currencies = useMemo(
    () =>
      prefs.calendarCurrencies.length > 0
        ? prefs.calendarCurrencies
        : extractCurrencies(symbol),
    [prefs, symbol],
  );
  const impacts = useMemo(
    () => CALENDAR_IMPACTS.filter((impact) => prefs.calendarImpacts.includes(impact)),
    [prefs],
  );
  const timeZone = resolveZone(prefs.timezone);
  const bubbleColors = useMemo(
    () => ({
      // Every colour comes from the chart theme, so a light chart gets light
      // bubbles without a second palette.
      high: colors.down,
      medium: colors.orderLine,
      low: colors.text,
      holiday: colors.watermark,
      text: colors.text,
      background: colors.background,
      border: colors.grid,
    }),
    [colors],
  );

  useEffect(() => {
    if (!enabled) return;
    const window = panelWindow(Date.now());
    calendarStore.setQuery({
      from: window.from,
      to: window.to,
      currencies,
      impact: impacts,
    });
  }, [enabled, currencies, impacts]);

  useEffect(() => {
    const series = seriesRef.current;
    if (!series || !enabled) return;
    const primitive = new NewsBubbles({
      events: state.events,
      timeZone,
      colors: bubbleColors,
      onShowInPanel: () => {
        window.dispatchEvent(new Event("oc-calendar-open"));
      },
    });
    try {
      series.attachPrimitive(primitive);
    } catch {
      return undefined;
    }
    return () => {
      try {
        series.detachPrimitive(primitive);
      } catch {
        /* the chart is already gone */
      }
      primitive.destroy();
    };
  }, [seriesRef, enabled, state.events, timeZone, bubbleColors, isDark, chartEpoch]);
}

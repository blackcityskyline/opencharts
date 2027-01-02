/**
 * Settings → Calendar tab (docs/ROADMAP.md → 46.4).
 *
 * The calendar settings live with the chart preferences: the same store the
 * chart reads, the same user/session scope, the same "settings changed" event.
 */

import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { User } from "lucide-react";
import { useChartPreferences, type ChartPreferences } from "../../hooks/useChartPreferences.ts";
import { CALENDAR_IMPACTS, type CalendarEvent, type CalendarImpact } from "../../ocd/calendar.ts";
import {
  calendarStore,
  nextHighImpact,
  type CalendarStore,
} from "../../ocd/calendar-store.ts";
import {
  countdown,
  eventTime,
  groupByDay,
  panelWindow,
} from "../../ocd/calendar-view.ts";
import { resolveZone } from "./chart-timezone.ts";
import { extractCurrencies } from "./utils.ts";

const IMPACT_STYLE: Record<CalendarImpact, string> = {
  high: "bg-destructive/20 text-destructive",
  medium: "bg-warning/20 text-warning",
  low: "bg-muted text-muted-foreground",
  holiday: "bg-secondary text-secondary-foreground",
};

/** The currencies the panel shows: the override, or the active symbol's. */
function calendarCurrencies(prefs: ChartPreferences, symbol: string): string[] {
  return prefs.calendarCurrencies.length > 0
    ? prefs.calendarCurrencies
    : extractCurrencies(symbol);
}

/** The levels the panel keeps, in a stable order the server also accepts. */
function calendarImpactLevels(prefs: ChartPreferences): CalendarImpact[] {
  return CALENDAR_IMPACTS.filter((impact) => prefs.calendarImpacts.includes(impact));
}

export interface CalendarPanelProps {
  symbol: string;
  /** A clock for the tests; defaults to the real one. */
  now?: () => number;
  /** The store to read; defaults to the shared one. */
  store?: CalendarStore;
}

export function CalendarPanel({
  symbol,
  now = Date.now,
  store = calendarStore,
}: CalendarPanelProps) {
  const prefs = useChartPreferences();
  const timeZone = resolveZone(prefs.timezone);
  const enabled = prefs.calendarEnabled;
  const currencies = useMemo(
    () => calendarCurrencies(prefs, symbol),
    // A fresh array identity is harmless: the store compares the joined list.
    [prefs, symbol],
  );
  const impacts = useMemo(() => calendarImpactLevels(prefs), [prefs]);

  const state = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const clock = useClock(now);

  // The window is a whole UTC day either side of now; recomputing it every
  // second yields the same numbers until midnight, and the store dedupes.
  const range = panelWindow(clock);
  const query = useMemo(
    () => ({
      from: range.from,
      to: range.to,
      currencies,
      impact: impacts,
    }),
    [range.from, range.to, currencies, impacts],
  );

  useEffect(() => {
    if (enabled) store.setQuery(query);
  }, [enabled, query, store]);

  const next = nextHighImpact(state.events, Math.floor(clock / 1000), currencies);
  const days = groupByDay(state.events, timeZone);

  if (!enabled) {
    return (
      <div className="h-full flex items-center justify-center px-4 text-center text-[11px] text-muted-foreground">
        The economic calendar is off. Turn it on in Settings → Calendar.
      </div>
    );
  }

  return (
    <div className="h-full flex flex-col text-[11px]">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-2 py-1 border-b border-outline shrink-0">
        <span className="font-medium uppercase tracking-wide text-[10px] text-muted-foreground">
          Next high impact
        </span>
        {next ? (
          <span data-testid="calendar-next" className="flex items-center gap-1.5">
            <span className="text-destructive">{countdown(next.ts - Math.floor(clock / 1000))}</span>
            <span className="font-semibold">{next.currency}</span>
            <span className="truncate max-w-[22rem]">{next.title}</span>
          </span>
        ) : (
          <span className="text-muted-foreground">none in this range</span>
        )}
        <button
          onClick={() => store.refresh()}
          disabled={state.loading}
          className="ml-auto rounded-control border border-outline px-2 py-0.5 text-[10px] text-foreground hover:bg-secondary disabled:opacity-50"
        >
          {state.loading ? "Loading…" : "Refresh"}
        </button>
      </div>

      {state.error && (
        <div className="px-2 py-1 text-destructive border-b border-outline" role="alert">
          {state.error}
        </div>
      )}

      <div className="flex-1 min-h-0 overflow-auto">
        <table className="w-full border-collapse">
          <thead className="sticky top-0 bg-card z-10 text-[10px] uppercase tracking-wide text-muted-foreground">
            <tr>
              <th className="text-left font-medium px-2 py-1 w-20">Time</th>
              <th className="text-left font-medium px-1 py-1 w-12">Ccy</th>
              <th className="text-left font-medium px-1 py-1 w-20">Impact</th>
              <th className="text-left font-medium px-1 py-1">Event</th>
              <th className="text-right font-medium px-1 py-1 w-20">Forecast</th>
              <th className="text-right font-medium px-1 py-1 w-20">Previous</th>
              <th className="text-right font-medium px-1 py-1 w-20">Actual</th>
            </tr>
          </thead>
          <tbody>
            {days.map((day) => (
              <DayRows key={day.key} label={day.label} events={day.events} timeZone={timeZone} />
            ))}
            {!state.loading && days.length === 0 && (
              <tr>
                <td colSpan={7} className="px-3 py-2 text-muted-foreground">
                  No events for these filters in this range.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function DayRows({
  label,
  events,
  timeZone,
}: {
  label: string;
  events: CalendarEvent[];
  timeZone: string;
}) {
  return (
    <>
      <tr>
        <td
          colSpan={7}
          className="px-2 py-1 bg-secondary/40 text-[10px] font-medium uppercase tracking-wide text-muted-foreground"
        >
          {label}
        </td>
      </tr>
      {events.map((event) => (
        <tr key={event.id} className="hover:bg-secondary/30 align-top">
          <td className="px-2 py-0.5 whitespace-nowrap text-muted-foreground">
            {eventTime(event, timeZone)}
          </td>
          <td className="px-1 py-0.5 font-semibold whitespace-nowrap">{event.currency}</td>
          <td className="px-1 py-0.5">
            <span
              className={`px-1.5 py-0.5 rounded-control text-[9px] font-medium uppercase ${IMPACT_STYLE[event.impact]}`}
            >
              {event.impact}
            </span>
          </td>
          <td className="px-1 py-0.5">
            {event.impact === "high" && <User className="inline icon-xs mr-1 text-destructive" />}
            {event.title}
          </td>
          <td className="px-1 py-0.5 text-right font-mono">{event.forecast || "--"}</td>
          <td className="px-1 py-0.5 text-right font-mono text-muted-foreground">
            {event.previous || "--"}
          </td>
          <td className="px-1 py-0.5 text-right font-mono font-semibold">
            {event.actual || "--"}
          </td>
        </tr>
      ))}
    </>
  );
}

/** A one-second clock; the countdown and the day window both read it. */
function useClock(now: () => number): number {
  const [clock, setClock] = useState(now);
  useEffect(() => {
    const id = setInterval(() => setClock(now()), 1000);
    return () => clearInterval(id);
  }, [now]);
  return clock;
}

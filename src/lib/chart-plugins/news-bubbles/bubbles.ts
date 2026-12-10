/**
 * Calendar bubbles on the time axis (docs/ROADMAP.md → 46.5).
 *
 * Pure layout data: which events become one bubble, which are on screen, and
 * how many are too many to draw. The primitive is only the canvas part.
 */

import type { CalendarEvent, CalendarImpact } from "../../../ocd/calendar.ts";
import { clockTime } from "../../../pages/trading/chart-timezone.ts";

export interface Bubble {
  /** The minute the bubble belongs to, UTC seconds (always a multiple of 60). */
  time: number;
  impact: CalendarImpact;
  currencies: string[];
  events: CalendarEvent[];
}

const RANK: Record<CalendarImpact, number> = {
  holiday: 0,
  low: 1,
  medium: 2,
  high: 3,
};

/** The strongest impact in the bubble decides its colour. */
export function strongest(events: readonly CalendarEvent[]): CalendarImpact {
  return events.reduce<CalendarImpact>(
    (worst, event) => (RANK[event.impact] > RANK[worst] ? event.impact : worst),
    "holiday",
  );
}

/** Events in the same minute become one bubble with a count. */
export function mergeBubbles(events: readonly CalendarEvent[]): Bubble[] {
  const byMinute = new Map<number, CalendarEvent[]>();
  for (const event of events) {
    const minute = Math.floor(event.ts / 60) * 60;
    const list = byMinute.get(minute);
    if (list) list.push(event);
    else byMinute.set(minute, [event]);
  }
  return [...byMinute.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([time, list]) => ({
      time,
      impact: strongest(list),
      currencies: [...new Set(list.map((event) => event.currency))],
      events: list,
    }));
}

/** The layer's cap; a denser range asks the reader to zoom in instead. */
export const MAX_BUBBLES = 200;

/** Bubbles inside the visible range, oldest first, capped at `MAX_BUBBLES`. */
export function visibleBubbles(
  events: readonly CalendarEvent[],
  fromSec: number,
  toSec: number,
  cap = MAX_BUBBLES,
): { bubbles: Bubble[]; capped: boolean } {
  const inside = mergeBubbles(events).filter(
    (bubble) => bubble.time >= fromSec && bubble.time <= toSec,
  );
  return { bubbles: inside.slice(0, cap), capped: inside.length > cap };
}

/** The popover's rows: label and value, already formatted for the chart zone. */
export function popoverRows(event: CalendarEvent, timeZone: string): Array<[string, string]> {
  const time =
    event.tsKind === "time"
      ? clockTime(event.ts * 1000, timeZone)
      : event.tsKind === "all_day"
        ? "All day"
        : "Tentative";
  return [
    ["Currency", event.currency],
    ["Impact", event.impact],
    ["Time", time],
    ["Forecast", event.forecast || "--"],
    ["Previous", event.previous || "--"],
    ["Actual", event.actual || "--"],
  ];
}

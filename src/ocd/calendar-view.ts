/**
 * Calendar formatting for the panel and the chart bubbles (46.4, 46.5).
 *
 * Pure functions on purpose: the chart timezone decides the day a 23:30 event
 * belongs to and the clock a row shows, so both views must ask the same code.
 */

import { clockTime } from "../pages/trading/chart-timezone.ts";
import type { CalendarEvent } from "./calendar.ts";

/** One UTC day either side of now, eight ahead: what the panel shows. */
export function panelWindow(nowMs: number): { from: number; to: number } {
  const day = 86_400_000;
  const startOfDay = Math.floor(nowMs / day) * day;
  return { from: (startOfDay - day) / 1000, to: (startOfDay + 8 * day) / 1000 };
}

/** `2026-12-10` in the chart timezone. */
export function dayKey(ts: number, timeZone: string): string {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  })
    .formatToParts(ts * 1000)
    .reduce<Record<string, string>>((all, part) => {
      all[part.type] = part.value;
      return all;
    }, {});
  return `${parts.year}-${parts.month}-${parts.day}`;
}

/** `Wed 10 Dec` in the chart timezone. */
export function dayLabel(ts: number, timeZone: string): string {
  return new Intl.DateTimeFormat("en-GB", {
    timeZone,
    weekday: "short",
    day: "2-digit",
    month: "short",
  }).format(ts * 1000);
}

/** `14:30`, or the site's own word for a masked time. */
export function eventTime(event: CalendarEvent, timeZone: string): string {
  if (event.tsKind === "all_day") return "All day";
  if (event.tsKind === "tentative") return "Tentative";
  return clockTime(event.ts * 1000, timeZone);
}

export interface CalendarDay {
  key: string;
  label: string;
  events: CalendarEvent[];
}

/** Events grouped by their day in the chart timezone, oldest first. */
export function groupByDay(events: readonly CalendarEvent[], timeZone: string): CalendarDay[] {
  const days: CalendarDay[] = [];
  for (const event of events) {
    const key = dayKey(event.ts, timeZone);
    const last = days[days.length - 1];
    if (last && last.key === key) {
      last.events.push(event);
    } else {
      days.push({ key, label: dayLabel(event.ts, timeZone), events: [event] });
    }
  }
  return days;
}

/** How far away a release is: `00:42`, `1h 03m`, `2d 04h`. */
export function countdown(seconds: number): string {
  const safe = Math.max(0, Math.floor(seconds));
  const days = Math.floor(safe / 86_400);
  const hours = Math.floor((safe % 86_400) / 3600);
  const minutes = Math.floor((safe % 3600) / 60);
  const secs = safe % 60;
  if (days > 0) return `${days}d ${String(hours).padStart(2, "0")}h`;
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, "0")}m`;
  if (minutes > 0) return `${minutes}m ${String(secs).padStart(2, "0")}s`;
  return `${secs}s`;
}

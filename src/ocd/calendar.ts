/**
 * Economic calendar client for the ocd build (docs/ROADMAP.md → 46.4).
 *
 * The server owns the feed, the month pages and the filters; this is only the
 * `/api/calendar` call. Times are UTC seconds, as everywhere in this build.
 */

import { ocdBaseUrl } from "./alerts.ts";

export type CalendarImpact = "low" | "medium" | "high" | "holiday";

export const CALENDAR_IMPACTS: readonly CalendarImpact[] = [
  "high",
  "medium",
  "low",
  "holiday",
];

export interface CalendarEvent {
  id: string;
  ts: number;
  tsKind: "time" | "tentative" | "all_day";
  currency: string;
  title: string;
  impact: CalendarImpact;
  forecast: string;
  previous: string;
  actual: string;
  source: string;
}

export interface CalendarQuery {
  /** UTC seconds, `[from, to)`. The server refuses a wider span than 31 days. */
  from: number;
  to: number;
  currencies?: string[];
  impact?: CalendarImpact[];
}

/** `?from=&to=&currencies=&impact=`; empty filters are omitted. */
export function calendarQuery(params: CalendarQuery): string {
  const query = new URLSearchParams({
    from: String(params.from),
    to: String(params.to),
  });
  if (params.currencies && params.currencies.length > 0) {
    query.set("currencies", params.currencies.join(","));
  }
  if (params.impact && params.impact.length > 0) {
    query.set("impact", params.impact.join(","));
  }
  return query.toString();
}

export const calendarApi = {
  async list(params: CalendarQuery, baseUrl = ocdBaseUrl()): Promise<CalendarEvent[]> {
    const response = await fetch(`${baseUrl}/api/calendar?${calendarQuery(params)}`, {
      credentials: "include",
    });
    const body = (await response.json().catch(() => null)) as
      | { events?: CalendarEvent[]; error?: { message?: string } }
      | null;
    if (!response.ok) {
      throw new Error(body?.error?.message ?? `calendar → ${response.status}`);
    }
    return Array.isArray(body?.events) ? body.events : [];
  },
};

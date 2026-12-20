/**
 * The calendar store (docs/ROADMAP.md → 46.4) — plain data, no React.
 *
 * The UI hands it the visible range and the filters; it keeps the last answer
 * and tells subscribers when it changes. One in-flight read at a time: a stale
 * answer from a slower request never overwrites a newer one.
 */

import { calendarApi, type CalendarEvent, type CalendarQuery } from "./calendar.ts";

export interface CalendarState {
  /** The query the current events belong to; `null` before the first read. */
  query: CalendarQuery | null;
  events: CalendarEvent[];
  loading: boolean;
  error: string | null;
  /** When the last good answer landed, epoch ms. */
  fetchedAt: number | null;
}

type Loader = (query: CalendarQuery) => Promise<CalendarEvent[]>;

function sameQuery(a: CalendarQuery | null, b: CalendarQuery): boolean {
  if (!a) return false;
  const key = (query: CalendarQuery) =>
    [query.from, query.to, (query.currencies ?? []).join(","), (query.impact ?? []).join(",")].join(
      "|",
    );
  return key(a) === key(b);
}

export class CalendarStore {
  private state: CalendarState = {
    query: null,
    events: [],
    loading: false,
    error: null,
    fetchedAt: null,
  };
  private listeners = new Set<() => void>();
  private sequence = 0;

  constructor(private readonly load: Loader = (query) => calendarApi.list(query)) {}

  getSnapshot = (): CalendarState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private emit(): void {
    for (const listener of [...this.listeners]) listener();
  }

  /** Read the range unless it is already the current query. */
  setQuery(query: CalendarQuery): void {
    const same = sameQuery(this.state.query, query);
    // The component re-renders every second for its countdown; an equal query
    // must not re-issue the request.
    if (same && (this.state.loading || this.state.fetchedAt !== null)) return;
    this.state = same
      ? { ...this.state, query, loading: true, error: null }
      : { query, events: [], loading: true, error: null, fetchedAt: null };
    this.emit();
    void this.read(query);
  }

  /** Re-read the current query (the refresh button). */
  refresh(): void {
    if (this.state.query) void this.read(this.state.query);
  }

  private async read(query: CalendarQuery): Promise<void> {
    const sequence = ++this.sequence;
    try {
      const events = await this.load(query);
      if (sequence !== this.sequence) return;
      this.state = {
        query,
        events,
        loading: false,
        error: null,
        fetchedAt: Date.now(),
      };
    } catch (error) {
      if (sequence !== this.sequence) return;
      this.state = {
        ...this.state,
        query,
        loading: false,
        error: error instanceof Error ? error.message : "the calendar could not be read",
      };
    }
    this.emit();
  }
}

export const calendarStore = new CalendarStore();

/** The next high-impact event still ahead of `nowSec`, filtered by currency. */
export function nextHighImpact(
  events: readonly CalendarEvent[],
  nowSec: number,
  currencies: readonly string[],
): CalendarEvent | null {
  return (
    events
      .filter(
        (event) =>
          event.impact === "high" &&
          event.ts > nowSec &&
          (currencies.length === 0 || currencies.includes(event.currency)),
      )
      .sort((a, b) => a.ts - b.ts)[0] ?? null
  );
}

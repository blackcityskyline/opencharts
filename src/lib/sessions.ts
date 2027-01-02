/**
 * Trading sessions as data (ROADMAP 38.1).
 *
 * A session is a wall-clock range in one IANA timezone. The browser has no
 * timezone database beyond `Intl`, and `Intl` only formats instants, so a
 * wall-clock time is converted to UTC with two rounds of offset lookup. That is
 * enough: an offset never changes twice inside one lookup distance.
 *
 * `sessionHour` counts *elapsed* hours from the session start, the same rule as
 * `server/crates/oc-core/src/sessions.rs`; the JSON fixture in
 * `server/fixtures/sessions/` keeps the two implementations honest.
 */

export interface SessionConfig {
  id: string;
  label?: string;
  start: string;
  end: string;
  tz: string;
}

export interface Session {
  id: string;
  label: string;
  /** Minutes after local midnight. */
  start: number;
  end: number;
  tz: string;
}

/** The three defaults, matching `oc_core::sessions::DEFAULT_SESSIONS`. */
export const DEFAULT_SESSIONS: Session[] = [
  { id: "asia", label: "Asia", start: 9 * 60, end: 18 * 60, tz: "Asia/Tokyo" },
  { id: "london", label: "London", start: 8 * 60, end: 17 * 60, tz: "Europe/London" },
  { id: "newyork", label: "New York", start: 8 * 60, end: 17 * 60, tz: "America/New_York" },
];

function minuteOfDay(value: string): number {
  const [hourPart, minutePart] = value.split(":");
  const hours = Number(hourPart);
  const minutes = Number(minutePart);
  if (!Number.isInteger(hours) || !Number.isInteger(minutes)) {
    throw new Error(`bad time of day: ${value}`);
  }
  if (hours < 0 || hours > 23 || minutes < 0 || minutes > 59) {
    throw new Error(`time of day out of range: ${value}`);
  }
  return hours * 60 + minutes;
}

/** Parse the shared/edited JSON shape (`OCD_SESSIONS`, kv `oc_sessions`). */
export function parseSessions(json: string): Session[] {
  const entries = JSON.parse(json) as SessionConfig[];
  if (!Array.isArray(entries)) throw new Error("expected a session list");
  return entries.map((entry) => ({
    id: entry.id,
    label: entry.label ?? entry.id,
    start: minuteOfDay(entry.start),
    end: minuteOfDay(entry.end),
    tz: entry.tz,
  }));
}

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(tz: string): Intl.DateTimeFormat {
  const existing = formatters.get(tz);
  if (existing) return existing;
  const created = new Intl.DateTimeFormat("en-US", {
    timeZone: tz,
    hourCycle: "h23",
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  formatters.set(tz, created);
  return created;
}

interface Wall {
  /** `YYYY-MM-DD` in that zone. */
  date: string;
  /** Seconds since local midnight. */
  seconds: number;
}

function wallClock(tz: string, seconds: number): Wall {
  const parts = formatter(tz).formatToParts(new Date(seconds * 1000));
  const get = (type: string): number =>
    Number(parts.find((part) => part.type === type)?.value ?? "0");
  const date = `${String(get("year")).padStart(4, "0")}-${String(get("month")).padStart(2, "0")}-${String(get("day")).padStart(2, "0")}`;
  return { date, seconds: get("hour") * 3600 + get("minute") * 60 + get("second") };
}

/** `YYYY-MM-DD` → seconds at 00:00 UTC on that date. */
function utcMidnight(date: string): number {
  const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
  return Date.UTC(year, month - 1, day) / 1000;
}

/** Offset of that zone from UTC at that instant, in seconds. */
function offsetSeconds(tz: string, seconds: number): number {
  const wall = wallClock(tz, seconds);
  return utcMidnight(wall.date) + wall.seconds - seconds;
}

/**
 * A wall-clock time in `tz` → UTC epoch seconds. Two passes: the first guesses
 * from the offset at the wrong instant, the second corrects it. A wall time
 * inside a spring-forward gap lands on the gap edge, which is what the server
 * does too.
 */
function localToUtc(tz: string, date: string, minutes: number): number {
  const wall = utcMidnight(date) + minutes * 60;
  const first = wall - offsetSeconds(tz, wall);
  return wall - offsetSeconds(tz, first);
}

/** 81.2: a wall-clock time in `tz` as epoch milliseconds (DST-correct). */
export function zonedWallTimeToUtcMs(
  tz: string,
  date: string,
  hour: number,
  minute: number,
): number {
  return localToUtc(tz, date, hour * 60 + minute) * 1000;
}

function shiftDate(date: string, days: number): string {
  return new Date((utcMidnight(date) + days * 86_400) * 1000).toISOString().slice(0, 10);
}

/** UTC start and end (exclusive) of the session on that local date. */
export function sessionWindow(session: Session, date: string): { start: number; end: number } {
  const start = localToUtc(session.tz, date, session.start);
  // An evening session runs into the next local day.
  const endDate = session.end <= session.start ? shiftDate(date, 1) : date;
  return { start, end: localToUtc(session.tz, endDate, session.end) };
}

/** 0-based elapsed hour inside the session, `null` outside it. */
export function sessionHour(session: Session, ts: number): number | null {
  const local = wallClock(session.tz, ts).date;
  for (const date of [local, shiftDate(local, -1)]) {
    const { start, end } = sessionWindow(session, date);
    if (ts >= start && ts < end) return Math.floor((ts - start) / 3600);
  }
  return null;
}

export function sessionContains(session: Session, ts: number): boolean {
  return sessionHour(session, ts) !== null;
}

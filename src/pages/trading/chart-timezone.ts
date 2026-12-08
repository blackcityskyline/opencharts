/**
 * Which clock the chart speaks in.
 *
 * The chart's own labels are UTC (the bar timestamps are). A trader in Berlin
 * or New York reads the same bars on a local clock, and an FX trader watches
 * the New York close. So the timezone is a user preference, and the axis, the
 * crosshair label, the corner clock and the snapshot footer all read it.
 */
export const EXCHANGE_TIMEZONE = "America/New_York";

/** `local`/`utc`/`exchange` are the three pin rows; anything else is an IANA id. */
export type ZoneId = "local" | "utc" | "exchange" | (string & {});

export function localTimeZone(): string {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

function valid(timeZone: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone });
    return true;
  } catch {
    return false;
  }
}

/** The IANA name a stored id stands for. An unknown id falls back to local. */
export function resolveZone(id: string | undefined): string {
  if (id === "utc") return "UTC";
  if (id === "exchange") return EXCHANGE_TIMEZONE;
  if (!id || id === "local") return localTimeZone();
  return valid(id) ? id : localTimeZone();
}

/** The row label for a stored id; only the pin rows get a friendly name. */
export function zoneName(id: string | undefined): string {
  if (id === "utc") return "UTC";
  if (id === "exchange") return `Exchange (${EXCHANGE_TIMEZONE})`;
  if (!id || id === "local") return "Local";
  return id;
}

/** Session offset at `at`, e.g. `UTC+3`, `UTC-4`, `UTC+5:30`; DST aware. */
export function zoneOffsetLabel(timeZone: string, at = Date.now()): string {
  const name =
    new Intl.DateTimeFormat("en-US", { timeZone, timeZoneName: "shortOffset" })
      .formatToParts(at)
      .find((part) => part.type === "timeZoneName")?.value ?? "GMT";
  const offset = name.replace(/^GMT/, "UTC");
  // `UTC+0`/`UTC-0` is just UTC to a reader.
  return /^UTC[+-]0$/.test(offset) ? "UTC" : offset;
}

function parts(timeZone: string, at: number, options: Intl.DateTimeFormatOptions) {
  const found = new Intl.DateTimeFormat("en-GB", { timeZone, hourCycle: "h23", ...options })
    .formatToParts(at)
    .reduce<Record<string, string>>((all, part) => {
      all[part.type] = part.value;
      return all;
    }, {});
  return found;
}

/** `14:03:27`. */
export function clockTime(at: number, timeZone: string): string {
  const p = parts(timeZone, at, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  return `${p.hour}:${p.minute}:${p.second}`;
}

/** `2026-12-08`. */
export function clockDate(at: number, timeZone: string): string {
  const p = parts(timeZone, at, { year: "numeric", month: "2-digit", day: "2-digit" });
  return `${p.year}-${p.month}-${p.day}`;
}

/** The corner clock: `14:03:27 UTC+3`. */
export function clockText(at: number, timeZone: string): string {
  return `${clockTime(at, timeZone)} ${zoneOffsetLabel(timeZone, at)}`;
}

/** The snapshot footer: date, time and zone, in one line. */
export function snapshotFooter(at: number, timeZone: string): string {
  return `${clockDate(at, timeZone)} ${clockTime(at, timeZone)} ${zoneOffsetLabel(timeZone, at)}`;
}

/**
 * Every zone the browser knows, for the dropdown's search. `Intl` has the list
 * already; no dataset to maintain. The offset suffix makes the rows readable
 * before choosing.
 */
export function ianaTimeZones(): string[] {
  const supported = (
    Intl as unknown as { supportedValuesOf?: (key: string) => string[] }
  ).supportedValuesOf?.("timeZone");
  const fallback = ["UTC", "Europe/London", "Europe/Berlin", "America/New_York", "Asia/Tokyo"];
  return supported && supported.length > 0 ? supported : fallback;
}

/** Search the IANA list; a query matches the id or its current offset. */
export function searchTimeZones(query: string, now = Date.now()): string[] {
  const wanted = query.trim().toLowerCase();
  if (!wanted) return ianaTimeZones().slice(0, 12);
  return ianaTimeZones()
    .filter(
      (zone) =>
        zone.toLowerCase().includes(wanted) ||
        zoneOffsetLabel(zone, now).toLowerCase().includes(wanted),
    )
    .slice(0, 12);
}

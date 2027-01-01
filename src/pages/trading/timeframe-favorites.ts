import { userData } from "../../lib/user-data.ts";
import {
  compareIntervals,
  DEFAULT_TIMEFRAMES,
  parseInterval,
  type Timeframe,
} from "./constants.ts";

/** Which intervals get a button on the toolbar, in ladder order. */
export const FAVORITES_KEY = "oc_favorite_timeframes";

/**
 * Deduplicate, drop keys that are not intervals, sort fastest first. Custom
 * intervals are kept: they can be favourited like any built-in row.
 */
function canonical(list: Iterable<unknown>): Timeframe[] {
  const keys = new Set<string>();
  for (const value of list) {
    if (typeof value === "string" && parseInterval(value) != null) keys.add(value);
  }
  return [...keys].sort(compareIntervals);
}

/**
 * Storage is user-editable, so anything that is not an array of known
 * intervals falls back to the default set. An explicitly empty list is kept:
 * the user may want the dropdown only.
 */
export function parseFavorites(raw: string | null): Timeframe[] {
  if (raw == null) return [...DEFAULT_TIMEFRAMES];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [...DEFAULT_TIMEFRAMES];
  }
  if (!Array.isArray(parsed)) return [...DEFAULT_TIMEFRAMES];
  return canonical(parsed);
}

export function serializeFavorites(favorites: readonly Timeframe[]): string {
  return JSON.stringify(canonical(favorites));
}

export function loadFavorites(): Timeframe[] {
  return parseFavorites(userData.get(FAVORITES_KEY));
}

export function saveFavorites(favorites: readonly Timeframe[]): void {
  userData.set(FAVORITES_KEY, serializeFavorites(favorites));
}

/** Add or remove one interval, returning a fresh, ladder-ordered list. */
export function toggleFavorite(
  current: readonly Timeframe[],
  tf: Timeframe,
): Timeframe[] {
  return canonical(current.includes(tf) ? current.filter((item) => item !== tf) : [...current, tf]);
}

/** Last three used intervals shown as chips on row 2 (docs/design/SHELL.md §3). */
export const RECENT_KEY = "oc_recent_timeframes";
const RECENT_FALLBACK: readonly Timeframe[] = ["15m", "1h", "4h"];

export function loadRecentTimeframes(): Timeframe[] {
  const raw = userData.get(RECENT_KEY);
  if (raw == null) return [...RECENT_FALLBACK];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [...RECENT_FALLBACK];
  }
  if (!Array.isArray(parsed)) return [...RECENT_FALLBACK];
  const unique: Timeframe[] = [];
  for (const value of parsed) {
    if (typeof value === "string" && parseInterval(value) != null && !unique.includes(value)) {
      unique.push(value);
    }
    if (unique.length === 3) break;
  }
  return unique.length > 0 ? unique : [...RECENT_FALLBACK];
}

/** Record one used interval at the front, keeping only the last three. */
export function recordRecentTimeframe(tf: Timeframe): Timeframe[] {
  if (parseInterval(tf) == null) return loadRecentTimeframes();
  const current = loadRecentTimeframes();
  const next = [tf, ...current.filter((item) => item !== tf)].slice(0, 3);
  userData.set(RECENT_KEY, JSON.stringify(next));
  return next;
}

import { safeStorage } from "../../lib/safe-storage.ts";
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
  return parseFavorites(safeStorage.getItem(FAVORITES_KEY));
}

export function saveFavorites(favorites: readonly Timeframe[]): void {
  safeStorage.setItem(FAVORITES_KEY, serializeFavorites(favorites));
}

/** Add or remove one interval, returning a fresh, ladder-ordered list. */
export function toggleFavorite(
  current: readonly Timeframe[],
  tf: Timeframe,
): Timeframe[] {
  return canonical(current.includes(tf) ? current.filter((item) => item !== tf) : [...current, tf]);
}

/**
 * Star click from the dropdown: the active interval can be added but never
 * removed. Otherwise the chart stays on an interval with no button.
 */
export function toggleFavoriteKeepingActive(
  current: readonly Timeframe[],
  tf: Timeframe,
  active: Timeframe,
): Timeframe[] {
  if (tf === active && current.includes(active)) return canonical(current);
  return toggleFavorite(current, tf);
}

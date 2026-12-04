import { safeStorage } from "../../lib/safe-storage.ts";
import { compareIntervals, parseInterval, TIMEFRAMES, type Timeframe } from "./constants.ts";

/** Intervals the user built in the picker's custom row. */
export const CUSTOM_INTERVALS_KEY = "oc_custom_intervals";

/** Parseable, not built in, deduplicated, fastest first. */
export function canonicalCustom(list: Iterable<unknown>): Timeframe[] {
  const builtIn = new Set(TIMEFRAMES);
  const keys = new Set<string>();
  for (const value of list) {
    if (typeof value !== "string" || builtIn.has(value) || parseInterval(value) == null) continue;
    keys.add(value);
  }
  return [...keys].sort(compareIntervals);
}

export function parseCustomIntervals(raw: string | null): Timeframe[] {
  if (raw == null) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? canonicalCustom(parsed) : [];
  } catch {
    return [];
  }
}

export function loadCustomIntervals(): Timeframe[] {
  return parseCustomIntervals(safeStorage.getItem(CUSTOM_INTERVALS_KEY));
}

export function saveCustomIntervals(list: readonly Timeframe[]): void {
  safeStorage.setItem(CUSTOM_INTERVALS_KEY, JSON.stringify(canonicalCustom(list)));
}

/** Add one interval; a duplicate or a built-in row is a no-op. */
export function addCustomInterval(list: readonly Timeframe[], tf: Timeframe): Timeframe[] {
  return canonicalCustom([...list, tf]);
}

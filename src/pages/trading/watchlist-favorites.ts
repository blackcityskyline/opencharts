import { useCallback, useEffect, useState } from "react";
import { userData, USER_DATA_CHANGED } from "../../lib/user-data.ts";

/**
 * The watchlist stars, shared by the watchlist panel and the symbol search.
 *
 * One key (`watchlist_favorites`, a JSON array of symbol names) lives behind
 * `userData`, so the kv driver persists it and another device's change reaches
 * both surfaces through `USER_DATA_CHANGED`.
 */
export const WATCHLIST_KEY = "watchlist_favorites";

export function parseWatchlistFavorites(raw: string | null): string[] {
  if (raw == null) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((name): name is string => typeof name === "string" && name !== "");
  } catch {
    return [];
  }
}

export function loadWatchlistFavorites(): string[] {
  return parseWatchlistFavorites(userData.get(WATCHLIST_KEY));
}

/** Add one symbol unless it is already on the watchlist. */
export function addWatchlistFavorite(name: string): string[] {
  const current = loadWatchlistFavorites();
  if (!name || current.includes(name)) return current;
  const next = [...current, name];
  userData.set(WATCHLIST_KEY, JSON.stringify(next));
  return next;
}

/** Add or remove one symbol and persist the result. Returns the new list. */
export function toggleWatchlistFavorite(name: string): string[] {
  const current = loadWatchlistFavorites();
  const next = current.includes(name)
    ? current.filter((item) => item !== name)
    : [...current, name];
  userData.set(WATCHLIST_KEY, JSON.stringify(next));
  return next;
}

/** Live set plus the toggle, kept in step across surfaces and devices. */
export function useWatchlistFavorites(): [Set<string>, (name: string) => void] {
  const [names, setNames] = useState<Set<string>>(() => new Set(loadWatchlistFavorites()));

  useEffect(() => {
    const onChanged = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== WATCHLIST_KEY) return;
      setNames(new Set(loadWatchlistFavorites()));
    };
    window.addEventListener(USER_DATA_CHANGED, onChanged);
    return () => window.removeEventListener(USER_DATA_CHANGED, onChanged);
  }, []);

  const toggle = useCallback((name: string) => {
    setNames(new Set(toggleWatchlistFavorite(name)));
  }, []);

  return [names, toggle];
}

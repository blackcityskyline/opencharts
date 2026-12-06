import { useEffect } from "react";

import { USER_DATA_CHANGED, userData } from "../lib/user-data.ts";
import { useTradingStore } from "../services/store.tsx";
import { wsClient } from "../services/ws.ts";

/**
 * What this terminal subscribes to (docs/ROADMAP.md → 26.3).
 *
 * The server streams whatever a tab asks for; asking for the whole venue list
 * meant ~3300 symbols per socket and every market ticking in every tab. The
 * terminal only needs what it shows: the chart's symbol and the starred
 * (watchlist) markets. There is no comparison-symbol feature in this fork, so
 * nothing else goes in; add it here when the chart grows one.
 */

export const WATCHLIST_KEY = "watchlist_favorites";

/** Chart symbol plus the watchlist, de-duplicated, empty entries dropped. */
export function interestSymbols(selected: string, watchlist: readonly string[]): string[] {
  return [...new Set([selected, ...watchlist].filter((symbol) => symbol.length > 0))];
}

export function useSymbolInterest(): void {
  const selectedSymbol = useTradingStore((state) => state.selectedSymbol);

  useEffect(() => {
    const publish = () => {
      const watchlist = userData.getJSON<string[]>(WATCHLIST_KEY, []);
      wsClient.setSymbolInterest(interestSymbols(selectedSymbol, watchlist));
    };
    publish();
    window.addEventListener(USER_DATA_CHANGED, publish);
    return () => window.removeEventListener(USER_DATA_CHANGED, publish);
  }, [selectedSymbol]);
}

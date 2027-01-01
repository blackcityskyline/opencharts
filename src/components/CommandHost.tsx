/** Mounts the dispatcher and the palette once per terminal (44.1). */

import { useEffect } from "react";
import { installCommandDispatcher, registerCommand, unregisterCommand } from "../lib/commands.ts";
import { addWatchlistFavorite } from "../pages/trading/watchlist-favorites.ts";
import { useTradingStore } from "../services/store.tsx";
import { SearchLauncher } from "../pages/trading/SearchLauncher.tsx";
import { HotkeyEditor } from "./HotkeyEditor.tsx";

export function CommandHost() {
  useEffect(() => {
    installCommandDispatcher();
  }, []);
  useEffect(() => {
    registerCommand({
      id: "watchlist.add_current",
      title: "Watchlist: add current symbol",
      defaultKey: "alt+w",
      run: () => {
        addWatchlistFavorite(useTradingStore.getState().selectedSymbol);
      },
    });
    return () => unregisterCommand("watchlist.add_current");
  }, []);
  return (
    <>
      <SearchLauncher />
      <HotkeyEditor />
    </>
  );
}

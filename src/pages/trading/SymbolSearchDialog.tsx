import { Search, Star, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { cn } from "../../lib/utils.ts";
import {
  filterSymbols,
  SYMBOL_TABS,
  venueLabel,
  type SearchableSymbol,
  type SymbolTabId,
} from "./symbol-search.ts";
import { useWatchlistFavorites } from "./watchlist-favorites.ts";

export interface SymbolSearchDialogProps {
  open: boolean;
  symbols: readonly SearchableSymbol[];
  selectedSymbol: string;
  onSelect: (symbol: string) => void;
  onClose: () => void;
}

/**
 * The centred symbol picker: one large panel with category tabs, instead of a
 * dropdown that opens in the ticker's corner. Search filters inside the tab;
 * Enter picks the first match, Escape closes.
 */
export function SymbolSearchDialog({
  open,
  symbols,
  selectedSymbol,
  onSelect,
  onClose,
}: SymbolSearchDialogProps) {
  const [tab, setTab] = useState<SymbolTabId>("all");
  const [query, setQuery] = useState("");
  const rows = useMemo(() => filterSymbols(symbols, tab, query), [symbols, tab, query]);
  const [watchlist, toggleWatchlist] = useWatchlistFavorites();

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setQuery("");
      onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  const close = () => {
    setQuery("");
    onClose();
  };
  const choose = (symbol: string) => {
    onSelect(symbol);
    close();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4" onClick={close}>
      <div
        role="dialog"
        aria-label="Symbol search"
        className="flex h-[560px] max-h-[88vh] w-[720px] max-w-[94vw] flex-col overflow-hidden rounded-lg border border-border bg-card shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-border px-4 py-3">
          <Search className="h-4 w-4 shrink-0 text-muted-foreground" />
          <input
            autoFocus
            placeholder="Search symbols..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && rows[0]) choose(rows[0].name);
            }}
            className="flex-1 bg-transparent text-base outline-none placeholder:text-muted-foreground"
          />
          <button onClick={close} className="rounded p-1 hover:bg-secondary" aria-label="Close symbol search">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div role="tablist" className="flex shrink-0 gap-0.5 overflow-x-auto border-b border-border px-2 py-1.5">
          {SYMBOL_TABS.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={tab === t.id}
              onClick={() => setTab(t.id)}
              className={cn(
                "shrink-0 whitespace-nowrap rounded px-2.5 py-1 text-xs transition-colors",
                tab === t.id
                  ? "bg-primary/15 font-semibold text-primary"
                  : "text-muted-foreground hover:bg-secondary hover:text-foreground",
              )}
            >
              {t.label}
            </button>
          ))}
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
          {rows.length === 0 ? (
            <div className="px-4 py-12 text-center text-sm text-muted-foreground">
              {query ? `No symbols match “${query}”` : "No symbols in this category"}
            </div>
          ) : (
            rows.map((s) => {
              const starred = watchlist.has(s.name);
              return (
                <div
                  key={s.id || s.name}
                  className={cn(
                    "flex w-full items-center gap-2 border-b border-border/40 px-4 py-2.5 text-sm hover:bg-secondary",
                    s.name === selectedSymbol && "bg-secondary",
                  )}
                >
                  <button
                    onClick={() => choose(s.name)}
                    className="flex min-w-0 flex-1 items-center justify-between gap-3 text-left"
                  >
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate font-semibold">{s.name}</span>
                      {s.displayName && s.displayName !== s.name && (
                        <span className="truncate text-xs text-muted-foreground">
                          {s.displayName}
                        </span>
                      )}
                    </span>
                    <span className="shrink-0 text-[10px] uppercase tracking-wide text-muted-foreground">
                      {venueLabel(s) || s.category || s.assetClass}
                    </span>
                  </button>
                  {/* Adds to the watchlist without picking the symbol. */}
                  <button
                    onClick={() => toggleWatchlist(s.name)}
                    aria-label={
                      starred
                        ? `Remove ${s.name} from watchlist`
                        : `Add ${s.name} to watchlist`
                    }
                    aria-pressed={starred}
                    className={cn(
                      "shrink-0 rounded p-1 transition-colors hover:bg-secondary",
                      starred
                        ? "text-yellow-400"
                        : "text-muted-foreground/40 hover:text-yellow-400",
                    )}
                  >
                    <Star className="h-3.5 w-3.5" fill={starred ? "currentColor" : "none"} />
                  </button>
                </div>
              );
            })
          )}
        </div>

        <div className="flex shrink-0 items-center justify-between border-t border-border px-4 py-2 text-[11px] text-muted-foreground">
          <span>
            {rows.length} {rows.length === 1 ? "symbol" : "symbols"}
          </span>
          <span>Enter selects the first match · Esc closes</span>
        </div>
      </div>
    </div>
  );
}

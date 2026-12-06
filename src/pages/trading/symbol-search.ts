/**
 * Symbol search categories.
 *
 * The tabs are the ones a TradingView-style picker shows; each maps onto the
 * feed's own `category` strings (`instrumentCategory` for OANDA, the
 * Hyperliquid registry labels for the perp feeds). A category the feed does
 * not offer simply lists nothing — the tab list stays stable across feeds.
 */

export type SymbolTabId =
  | "all"
  | "funds"
  | "equities"
  | "crypto"
  | "commodities"
  | "currencies"
  | "bonds"
  | "indices"
  | "formulas";

export interface SymbolTab {
  id: SymbolTabId;
  label: string;
  /** Feed categories this tab accepts, upper-cased. Empty = no filter. */
  categories: readonly string[];
}

export const SYMBOL_TABS: readonly SymbolTab[] = [
  { id: "all", label: "All", categories: [] },
  { id: "funds", label: "Funds", categories: ["FUNDS", "FUND", "ETF"] },
  {
    id: "equities",
    label: "Equities",
    categories: ["EQUITIES", "EQUITY", "STOCKS", "STOCK", "SHARES"],
  },
  { id: "crypto", label: "Crypto", categories: ["CRYPTO", "CRYPTOCURRENCIES"] },
  {
    id: "commodities",
    label: "Commodities",
    categories: ["COMMODITIES", "COMMODITY", "METALS", "METAL", "ENERGY", "AGRICULTURE"],
  },
  { id: "currencies", label: "Currencies", categories: ["CURRENCIES", "CURRENCY", "FOREX", "FX"] },
  { id: "bonds", label: "Bonds", categories: ["BONDS", "BOND", "FIXED INCOME"] },
  { id: "indices", label: "Indices", categories: ["INDICES", "INDEXES", "INDEX"] },
  { id: "formulas", label: "Custom formulas", categories: ["FORMULA", "FORMULAS", "CUSTOM"] },
];

export interface SearchableSymbol {
  id?: string;
  name: string;
  displayName?: string | null;
  assetClass?: string;
  category?: string;
  /** Venue that serves it (`oanda`, `binance`, `bybit`), from `/api/symbols`. */
  source?: string;
  /** `fx`, `spot` or `perp`. */
  market?: string;
}

const VENUE_LABELS: Record<string, string> = {
  oanda: "OANDA",
  binance: "Binance",
  bybit: "Bybit",
};

const MARKET_LABELS: Record<string, string> = {
  fx: "FX",
  spot: "Spot",
  perp: "Perp",
};

/**
 * "Binance · Spot" — the label next to a crypto row, so two rows named
 * `BTCUSDT` from different venues are told apart. Empty for a feed that does
 * not name its venue.
 */
export function venueLabel(symbol: SearchableSymbol): string {
  const venue = VENUE_LABELS[symbol.source ?? ""];
  if (!venue) return "";
  const market = MARKET_LABELS[symbol.market ?? ""];
  return market ? `${venue} · ${market}` : venue;
}

/** A symbol the picker shows under "Custom formulas": `NAME(...)`-style. */
export function isFormulaSymbol(symbol: SearchableSymbol): boolean {
  return /^[^()\s]+\(.*\)$/.test(symbol.name);
}

/** Apply a tab and the search box to the symbol list, preserving feed order. */
export function filterSymbols<T extends SearchableSymbol>(
  symbols: readonly T[],
  tab: SymbolTabId,
  query: string,
): T[] {
  const needle = query.trim().toLowerCase();
  const def = SYMBOL_TABS.find((t) => t.id === tab) ?? SYMBOL_TABS[0]!;
  return symbols.filter((s) => {
    const category = (s.category ?? s.assetClass ?? "").toUpperCase();
    const inTab =
      tab === "formulas"
        ? isFormulaSymbol(s) || def.categories.includes(category)
        : def.categories.length === 0 || def.categories.includes(category);
    if (!inTab) return false;
    if (!needle) return true;
    return (
      s.name.toLowerCase().includes(needle) ||
      (s.displayName ?? "").toLowerCase().includes(needle) ||
      category.toLowerCase().includes(needle) ||
      venueLabel(s).toLowerCase().includes(needle)
    );
  });
}

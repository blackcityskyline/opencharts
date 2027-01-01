import { ocdBaseUrl } from "../../ocd/alerts.ts";
import { safeStorage } from "../../lib/safe-storage.ts";
import { parseLayouts } from "./chart-layouts.ts";

/** Data helpers for the 80.2 search launcher; pure so the rules are testable. */

export interface LauncherSymbol {
  id?: string;
  name: string;
  displayName?: string | null;
  assetClass?: string;
  category?: string;
  source?: string;
  market?: string;
}

export type LauncherTabId =
  | "all"
  | "equities"
  | "futures"
  | "crypto"
  | "forex"
  | "commodities"
  | "indices"
  | "bonds"
  | "funds"
  | "economy";

interface TabDef {
  id: LauncherTabId;
  label: string;
  categories: readonly string[];
}

export const LAUNCHER_TABS: readonly TabDef[] = [
  { id: "all", label: "All", categories: [] },
  {
    id: "equities",
    label: "Equities",
    categories: ["EQUITIES", "EQUITY", "STOCKS", "STOCK", "SHARES"],
  },
  { id: "futures", label: "Futures", categories: ["FUTURES", "FUTURE"] },
  { id: "crypto", label: "Crypto", categories: ["CRYPTO", "CRYPTOCURRENCIES"] },
  { id: "forex", label: "Forex", categories: ["FOREX", "FX", "CURRENCIES", "CURRENCY"] },
  {
    id: "commodities",
    label: "Commodities",
    categories: ["COMMODITIES", "COMMODITY", "METALS", "METAL", "ENERGY", "AGRICULTURE"],
  },
  { id: "indices", label: "Indices", categories: ["INDICES", "INDEXES", "INDEX"] },
  { id: "bonds", label: "Bonds", categories: ["BONDS", "BOND", "FIXED INCOME"] },
  { id: "funds", label: "Funds", categories: ["FUNDS", "FUND", "ETF"] },
  { id: "economy", label: "Economy", categories: [] },
];

const VENUE_LABELS: Record<string, string> = {
  oanda: "OANDA",
  binance: "Binance",
  bybit: "Bybit",
  ctrader: "cTrader",
};

const MARKET_LABELS: Record<string, string> = {
  fx: "FX",
  spot: "Spot",
  perp: "Perp",
};

export function venueName(symbol: LauncherSymbol): string {
  const source = symbol.source ?? "";
  if (VENUE_LABELS[source]) return VENUE_LABELS[source]!;
  if (!source) return "—";
  return source[0]!.toUpperCase() + source.slice(1);
}

export function kindLabel(symbol: LauncherSymbol): string {
  const market = symbol.market ?? "";
  if (MARKET_LABELS[market]) return MARKET_LABELS[market]!;
  return categoryLabel(symbol.category ?? symbol.assetClass ?? "");
}

export function variantLabel(symbol: LauncherSymbol): string {
  return `${venueName(symbol)} ${kindLabel(symbol)}`;
}

export function categoryLabel(raw: string): string {
  const def = LAUNCHER_TABS.find((tab) => tab.categories.includes(raw.toUpperCase()));
  if (def) return def.label;
  if (!raw) return "—";
  return raw
    .toLowerCase()
    .replace(/\b\w/g, (letter) => letter.toUpperCase());
}

export function normalizeTicker(name: string): string {
  const bare = name.includes(":") ? name.slice(name.lastIndexOf(":") + 1) : name;
  return bare
    .replace(/\.P$/i, "")
    .replace(/[_/-]/g, "")
    .toUpperCase();
}

export interface VariantGroup {
  key: string;
  symbol: string;
  displayName: string | null;
  category: string;
  tab: LauncherTabId | null;
  variants: LauncherSymbol[];
}

export interface GroupOptions {
  tab: LauncherTabId;
  quick: string;
  exchanges: ReadonlySet<string>;
  query: string;
  compareBaseline?: string | null;
}

function groupTab(symbol: LauncherSymbol): LauncherTabId | null {
  const raw = (symbol.category ?? symbol.assetClass ?? "").toUpperCase();
  if (!raw) return null;
  const def = LAUNCHER_TABS.find(
    (tab) => tab.id !== "all" && tab.id !== "economy" && tab.categories.includes(raw),
  );
  return def?.id ?? null;
}

export function groupSymbols<T extends LauncherSymbol>(symbols: readonly T[]): VariantGroup[] {
  const groups = new Map<string, VariantGroup>();
  for (const symbol of symbols) {
    if (!symbol.name || /^formula$/i.test(symbol.category ?? "")) continue;
    const key = normalizeTicker(symbol.name);
    if (!key) continue;
    const existing = groups.get(key);
    if (existing) {
      existing.variants.push(symbol);
      if (!existing.displayName && symbol.displayName && symbol.displayName !== symbol.name) {
        existing.displayName = symbol.displayName;
      }
      continue;
    }
    groups.set(key, {
      key,
      symbol: key,
      displayName:
        symbol.displayName && symbol.displayName !== symbol.name ? symbol.displayName : null,
      category: symbol.category ?? symbol.assetClass ?? "",
      tab: groupTab(symbol),
      variants: [symbol],
    });
  }
  return [...groups.values()];
}

export function availableTabs(groups: readonly VariantGroup[], hasCalendar: boolean): TabDef[] {
  return LAUNCHER_TABS.filter((tab) => {
    if (tab.id === "all") return groups.length > 0 || hasCalendar;
    if (tab.id === "economy") return hasCalendar;
    return groups.some((group) => group.tab === tab.id);
  });
}

export interface QuickFilter {
  id: string;
  label: string;
}

export function quickFiltersFor(groups: readonly VariantGroup[]): QuickFilter[] {
  const filters: QuickFilter[] = [{ id: "all", label: "All" }];
  const has = (fn: (group: VariantGroup) => boolean) => groups.some(fn);
  if (has((group) => group.tab === "equities")) filters.push({ id: "stocks", label: "Stocks" });
  if (has((group) => group.tab === "futures")) filters.push({ id: "futures", label: "Futures" });
  if (
    has((group) =>
      (group.category ?? "").toUpperCase().split(/[\s_]+/).includes("OPTIONS"),
    )
  ) {
    filters.push({ id: "options", label: "Options" });
  }
  return filters;
}

export function exchangeOptions(groups: readonly VariantGroup[]): QuickFilter[] {
  const seen = new Map<string, string>();
  for (const group of groups) {
    for (const variant of group.variants) {
      const source = variant.source ?? "";
      if (!source || seen.has(source)) continue;
      seen.set(source, venueName(variant));
    }
  }
  return [...seen.entries()].map(([id, label]) => ({ id, label }));
}

function matchesQuick(group: VariantGroup, quick: string): boolean {
  if (quick === "all") return true;
  if (quick === "stocks") return group.tab === "equities";
  if (quick === "futures") return group.tab === "futures";
  if (quick === "options") return group.variants.some((variant) =>
    (variant.category ?? "").toUpperCase().split(/[\s_]+/).includes("OPTIONS"),
  );
  return true;
}

export function filterAssets(
  groups: readonly VariantGroup[],
  options: GroupOptions,
  recent: readonly string[] = [],
): VariantGroup[] {
  const needle = options.query.trim().toLowerCase();
  const filtered = groups.filter((group) => {
    if (options.tab !== "all" && group.tab !== options.tab) return false;
    if (!matchesQuick(group, options.quick)) return false;
    if (options.exchanges.size > 0) {
      const hit = group.variants.some((variant) => options.exchanges.has(variant.source ?? ""));
      if (!hit) return false;
    }
    if (options.compareBaseline && group.key === normalizeTicker(options.compareBaseline)) {
      return false;
    }
    if (!needle) return true;
    return group.variants.some((variant) => {
      const haystack = [
        group.symbol,
        variant.name,
        variant.displayName ?? "",
        categoryLabel(group.category),
        venueName(variant),
        kindLabel(variant),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(needle);
    });
  });
  if (needle || recent.length === 0) return filtered;
  const rank = (group: VariantGroup): number => {
    for (let i = 0; i < recent.length; i += 1) {
      const entry = recent[i]!;
      if (
        group.variants.some((variant) => variant.name === entry) ||
        normalizeTicker(entry) === group.key
      ) {
        return i;
      }
    }
    return recent.length;
  };
  return [...filtered].sort((a, b) => rank(a) - rank(b));
}

export interface ParsedRatio {
  left: string;
  right: string;
}

export function parseRatio(query: string): ParsedRatio | null {
  const match = /^([A-Za-z0-9._:-]+)\s*\/\s*([A-Za-z0-9._:-]+)$/.exec(query.trim());
  if (!match) return null;
  const left = match[1]!;
  const right = match[2]!;
  if (!left || !right || left.toLowerCase() === right.toLowerCase()) return null;
  return { left, right };
}

export function resolveSymbol(
  groups: readonly VariantGroup[],
  token: string,
): { group: VariantGroup; variant: LauncherSymbol } | null {
  const wanted = token.trim().toLowerCase();
  const normalized = normalizeTicker(token);
  for (const group of groups) {
    for (const variant of group.variants) {
      if (
        variant.name.toLowerCase() === wanted ||
        (variant.id ?? "").toLowerCase() === wanted ||
        normalizeTicker(variant.name) === normalized
      ) {
        return { group, variant };
      }
    }
  }
  return null;
}

export interface MarketSnapshot {
  price: number | null;
  changePct: number | null;
  closes: number[];
  live: boolean;
  historyDays: number | null;
}

export const EMPTY_SNAPSHOT: MarketSnapshot = {
  price: null,
  changePct: null,
  closes: [],
  live: false,
  historyDays: null,
};

export function formatPrice(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return "—";
  const abs = Math.abs(value);
  const digits = abs >= 100 ? 2 : abs >= 1 ? 4 : 6;
  return value.toLocaleString("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: digits,
  });
}

export function formatChange(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return "—";
  const sign = value > 0 ? "+" : "";
  return `${sign}${value.toFixed(2)}%`;
}

interface QuoteRow {
  symbol?: string;
  bid?: number;
  ask?: number;
  ts?: number;
}

interface ArchiveBar {
  close?: number;
}

async function readJson<T>(url: string, fallback: T): Promise<T> {
  try {
    const response = await fetch(url, { credentials: "include" });
    if (!response.ok) return fallback;
    return (await response.json()) as T;
  } catch {
    return fallback;
  }
}

/**
 * Quotes for the price/change and archive D1 closes for the sparkline. A
 * failed or empty answer stays null; nothing is invented.
 */
export async function fetchLauncherSnapshots(
  names: readonly string[],
  nowSec: number,
): Promise<Record<string, MarketSnapshot>> {
  const unique = [...new Set(names.filter(Boolean))];
  const result: Record<string, MarketSnapshot> = {};
  if (unique.length === 0) return result;
  const base = ocdBaseUrl();
  const quotes = await readJson<QuoteRow[]>(
    `${base}/api/quotes?symbols=${encodeURIComponent(unique.join(","))}`,
    [],
  );
  const quoteBySymbol = new Map<string, QuoteRow>();
  if (Array.isArray(quotes)) {
    for (const quote of quotes) {
      if (typeof quote?.symbol === "string") quoteBySymbol.set(quote.symbol, quote);
    }
  }
  const from = Math.floor(nowSec) - 31 * 86400;
  const to = Math.floor(nowSec);
  const bars = await Promise.all(
    unique.map((name) =>
      readJson<ArchiveBar[]>(
        `${base}/api/archive/candles?symbol=${encodeURIComponent(name)}&tf=D1&from=${from}&to=${to}`,
        [],
      ),
    ),
  );
  unique.forEach((name, index) => {
    const quote = quoteBySymbol.get(name);
    const closes = (Array.isArray(bars[index]) ? bars[index]! : [])
      .map((bar) => Number(bar?.close))
      .filter((value) => Number.isFinite(value));
    const lastClose = closes.length > 0 ? closes[closes.length - 1]! : null;
    const prevClose = closes.length > 1 ? closes[closes.length - 2]! : null;
    const quoteBid = Number(quote?.bid);
    const quoteAsk = Number(quote?.ask);
    const hasQuote =
      Number.isFinite(quoteBid) &&
      Number.isFinite(quoteAsk) &&
      quoteBid > 0 &&
      quoteAsk > 0;
    const price = hasQuote ? (quoteBid + quoteAsk) / 2 : lastClose;
    const changePct =
      price != null && prevClose != null && prevClose !== 0
        ? ((price - prevClose) / prevClose) * 100
        : null;
    result[name] = {
      price,
      changePct,
      closes,
      live: hasQuote,
      historyDays: null,
    };
  });
  return result;
}

/** Archive depth per symbol from `/api/archive/status`; empty when unknown. */
export async function fetchArchiveDays(): Promise<Record<string, number>> {
  const base = ocdBaseUrl();
  const body = await readJson<{
    symbols?: Array<{ symbol?: string; days?: number }>;
  }>(`${base}/api/archive/status`, {});
  const days: Record<string, number> = {};
  for (const row of body.symbols ?? []) {
    if (typeof row.symbol === "string" && typeof row.days === "number") {
      days[row.symbol] = row.days;
      days[normalizeTicker(row.symbol)] = row.days;
    }
  }
  return days;
}

export const RECENT_SYMBOLS_KEY = "oc_recent_symbols";

export function loadRecentSymbols(): string[] {
  const raw = safeStorage.getItem(RECENT_SYMBOLS_KEY);
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((value): value is string => typeof value === "string" && value !== "")
      : [];
  } catch {
    return [];
  }
}

export function recordRecentSymbol(name: string): void {
  if (!name) return;
  const next = [name, ...loadRecentSymbols().filter((entry) => entry !== name)].slice(0, 10);
  safeStorage.setItem(RECENT_SYMBOLS_KEY, JSON.stringify(next));
}

/** Symbols currently on the chart from the active saved layout(s), plus the primary. */
export function chartSymbolsFromStorage(selectedSymbol: string): string[] {
  const found: string[] = [selectedSymbol];
  if (typeof window === "undefined") return found;
  try {
    for (let i = 0; i < window.localStorage.length; i += 1) {
      const key = window.localStorage.key(i);
      if (!key || !key.startsWith("oc_chart_layouts")) continue;
      const parsed = parseLayouts(window.localStorage.getItem(key));
      const active = parsed?.layouts.find((layout) => layout.name === parsed.active);
      for (const cell of active?.cells ?? []) {
        if (cell.symbol && !found.includes(cell.symbol)) found.push(cell.symbol);
      }
    }
  } catch {
    // Storage can be unavailable in private modes; the primary still shows.
  }
  return found;
}

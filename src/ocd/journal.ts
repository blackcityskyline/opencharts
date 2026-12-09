/**
 * Trade journal client for the ocd build (docs/ROADMAP.md → 42.10).
 *
 * Thin wrappers around `/api/journal`: the server owns filtering, grouping and
 * the arithmetic; the UI only renders the answer.
 */

import { ocdBaseUrl } from "./alerts.ts";

export interface JournalTag {
  id: string;
  name: string;
  color: string | null;
}

export interface JournalTrade {
  id: string;
  accountId: string | null;
  symbol: string;
  side: "buy" | "sell";
  openedAt: number;
  closedAt: number | null;
  status: "open" | "closed";
  lotsTotal: number;
  entryAvg: number;
  exitAvg: number | null;
  initialStop: number | null;
  initialTake: number | null;
  riskAmount: number | null;
  gross: number;
  commission: number;
  swap: number;
  net: number;
  rMultiple: number | null;
  mae: number | null;
  mfe: number | null;
  session: string | null;
  weekday: number | null;
  setup: string | null;
  rating: number | null;
  starred: boolean;
  source: string;
  createdAt: number;
  updatedAt: number;
  tags: JournalTag[];
}

export interface JournalFilters {
  /** Comma-separated account ids. */
  accounts?: string;
  group?: string;
  symbol?: string;
  tag?: string;
  from?: number;
  to?: number;
  side?: string;
  result?: "win" | "loss" | "be" | string;
  source?: string;
  setup?: string;
  starred?: boolean;
  limit?: number;
  offset?: number;
  groupBy?: string;
}

export interface EquityPoint {
  ts: number;
  net: number;
}

export interface JournalStats {
  count: number;
  wins: number;
  losses: number;
  winRate: number;
  avgWin: number;
  avgLoss: number;
  avgR: number;
  expectancy: number;
  profitFactor: number | null;
  gross: number;
  net: number;
  maxDrawdown: number;
  best: number | null;
  worst: number | null;
  equity: EquityPoint[];
}

export interface StatsResponse {
  stats: JournalStats;
  groupBy?: string;
  groups?: Array<{ key: string; stats: JournalStats }>;
}

export interface TradeListResponse {
  trades: JournalTrade[];
  total: number;
  limit: number;
  offset: number;
}

export function journalQuery(filters: JournalFilters): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(filters)) {
    if (value == null || value === "" || value === false) continue;
    params.set(key, String(value));
  }
  return params.toString();
}

async function get<T>(path: string, filters: JournalFilters = {}, baseUrl = ocdBaseUrl()): Promise<T> {
  const query = journalQuery(filters);
  const response = await fetch(`${baseUrl}/api/journal/${path}${query ? `?${query}` : ""}`, {
    credentials: "include",
  });
  const body = (await response.json().catch(() => null)) as
    | (T & { error?: { message?: string } })
    | null;
  if (!response.ok) {
    throw new Error(body?.error?.message ?? `journal → ${response.status}`);
  }
  return body as T;
}

export const journalApi = {
  list: (filters: JournalFilters = {}, baseUrl = ocdBaseUrl()) =>
    get<TradeListResponse>("trades", filters, baseUrl),
  stats: (filters: JournalFilters = {}, baseUrl = ocdBaseUrl()) =>
    get<StatsResponse>("stats", filters, baseUrl),
  tags: (baseUrl = ocdBaseUrl()) => get<JournalTag[]>("tags", {}, baseUrl),
};

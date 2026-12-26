/**
 * Experiment records (docs/ROADMAP.md → 56.8).
 *
 * The server keeps every recorded run in a git repository; this client lists
 * them, shows two records side by side and queues a re-run of the exact source
 * and config a record holds. Nothing here writes money or a strategy by
 * itself.
 */

import { ocdBaseUrl } from "./alerts.ts";

export interface ExperimentSummary {
  ok?: boolean;
  cancelled?: boolean;
  fills?: number;
  orders?: number;
  trades?: number;
  balance?: number;
  equity?: number;
}

export interface ExperimentRun {
  id: string;
  createdAt?: number;
  strategy?: { name?: string | null; hash?: string; sourceHash?: string; strippedHash?: string };
  symbol?: string;
  resultHash?: string;
  summary?: ExperimentSummary;
  /** Only `get` carries these. */
  parameters?: Record<string, unknown>;
  dataRange?: { steps?: number; from?: number | null; to?: number | null };
  trades?: Array<Record<string, unknown>>;
}

async function call<T>(path: string, init: RequestInit, baseUrl: string): Promise<T> {
  const response = await fetch(`${baseUrl}/api/backtest/${path}`, {
    credentials: "include",
    ...init,
  });
  if (!response.ok) {
    const error = (await response.json().catch(() => null)) as
      | { error?: { message?: string } }
      | null;
    throw new Error(error?.error?.message ?? `ocd: backtest → ${response.status}`);
  }
  return (await response.json()) as T;
}

export interface ExperimentStats {
  count: number;
  wins: number;
  losses: number;
  winRate: number;
  avgR: number;
  expectancy: number;
  profitFactor: number | null;
  net: number;
  maxDrawdown: number;
  equity: Array<{ ts: number; net: number }>;
}

export interface ExperimentGroup {
  key: string;
  stats: ExperimentStats;
}

export interface ExperimentTrade {
  symbol: string;
  side: "long" | "short";
  lots: number;
  entry: number;
  exit: number;
  openedAt: number;
  closedAt: number;
  gross: number;
  net: number;
  mfe?: number | null;
  mae?: number | null;
  /** Net over the money the entry stop risked; absent when there was no stop. */
  r?: number | null;
}

export interface ExperimentReport {
  run: string;
  strategy?: ExperimentRun["strategy"];
  symbol?: string;
  resultHash?: string;
  /** The parameter sets a sweep tried (56.10); absent for a one-off run. */
  trials?: number | null;
  stats: ExperimentStats;
  groups: {
    session: ExperimentGroup[];
    hour: ExperimentGroup[];
    weekday: ExperimentGroup[];
  };
  trades: ExperimentTrade[];
}

export const experimentsApi = {
  async list(baseUrl = ocdBaseUrl()): Promise<ExperimentRun[]> {
    const answer = await call<{ runs: ExperimentRun[] }>("runs", {}, baseUrl);
    return answer.runs ?? [];
  },
  get: (id: string, baseUrl = ocdBaseUrl()) =>
    call<ExperimentRun>(`runs/${encodeURIComponent(id)}`, {}, baseUrl),
  report: (id: string, baseUrl = ocdBaseUrl()) =>
    call<ExperimentReport>(`runs/${encodeURIComponent(id)}/report`, {}, baseUrl),
  rerun: (id: string, baseUrl = ocdBaseUrl()) =>
    call<{ id: string }>(`runs/${encodeURIComponent(id)}/rerun`, { method: "POST" }, baseUrl),
};

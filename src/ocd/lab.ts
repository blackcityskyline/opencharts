/**
 * The lab dashboard's client (docs/ROADMAP.md → 52.4).
 *
 * Two read-only endpoints: every paper account with its headline, and one
 * account with its book, curve and drawdown. The journal client (42.x) answers
 * the statistics; nothing here writes money.
 */

import { ocdBaseUrl } from "./alerts.ts";
import type { OcdAccount } from "./trading.ts";

/** `CostModel` of 52.1, as the account row serves it. */
export interface LabCostModel {
  spread: "fixed" | "archive" | string;
  spreadPips: number;
  commissionPerLot: number;
  swap: boolean;
  /** Per-side overnight rates; absent on an older row or a profile. */
  swapLong?: number;
  swapShort?: number;
  slippagePips: number;
}

export interface LabLimits {
  maxDailyLoss?: number | null;
  maxTotalDrawdown?: number | null;
  maxOpenPositions?: number | null;
  maxLots?: number | null;
  allowedSymbols?: string[];
  tradingHours?: { from: string; to: string } | null;
}

/** One account of the lab, with the fields 52.1 added to `OcdAccount`. */
export interface LabAccount extends OcdAccount {
  description: string;
  goal: string;
  hypothesis: string;
  leverage: number;
  costModel: LabCostModel;
  limits: LabLimits;
  kind: "human" | "agent" | "strategy" | string;
  status: "active" | "paused" | "finished" | string;
  statusReason: string;
  finishedAt?: number | null;
  period: number;
}

/** One line of `GET /api/lab/accounts`. */
export interface LabRow {
  account: LabAccount;
  balance: number;
  equity: number;
  openPositions: number;
  /** `initialBalance - equity`; negative while the account is up. */
  drawdown: number;
}

/** One point of the 52.2 equity record. */
export interface LabEquityPoint {
  ts: number;
  period: number;
  kind: "fill" | "close" | "deposit" | "withdrawal" | "reset" | "sample" | string;
  balance: number;
  equity: number;
}

/** One working order, as the broker serialises it. */
export interface LabOrder {
  id: string;
  symbol: string;
  side: "buy" | "sell";
  kind: string;
  lots: number;
  price: number | null;
  stop: number | null;
  take: number | null;
  status: string;
  created_at?: number;
}

/** One open position, as the broker serialises it (snake_case fields). */
export interface LabPosition {
  id: string;
  symbol: string;
  side: "buy" | "sell";
  lots: number;
  entry: number;
  stop: number | null;
  take: number | null;
  opened_at: number;
}

/** One dated note on a lab account (78.3). */
export interface LabNote {
  id: string;
  ts: number;
  body: string;
}

/** `GET /api/lab/accounts/:id`. */
export interface LabDetail {
  account: LabAccount;
  currency?: string;
  balance: number;
  equity: number;
  initialBalance: number;
  drawdown: number;
  positions: LabPosition[];
  orders?: LabOrder[];
  notes?: LabNote[];
  curve: LabEquityPoint[];
  /** Symbols the mark could not convert (70.16); empty when the book is priced. */
  unpriced?: string[];
}

async function get<T>(path: string, baseUrl: string): Promise<T> {
  const response = await fetch(`${baseUrl}/api/lab/${path}`, { credentials: "include" });
  if (!response.ok) throw new Error(`ocd: lab → ${response.status}`);
  return (await response.json()) as T;
}

async function failure(response: Response, label: string): Promise<Error> {
  const error = (await response.json().catch(() => null)) as
    | { error?: { message?: string } }
    | null;
  return new Error(error?.error?.message ?? `ocd: ${label} → ${response.status}`);
}

async function send<T>(
  path: string,
  method: string,
  body: unknown,
  baseUrl: string,
): Promise<T> {
  const response = await fetch(`${baseUrl}/api/accounts/${path}`, {
    method,
    credentials: "include",
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) throw await failure(response, "accounts");
  return (await response.json()) as T;
}

async function post<T>(path: string, body: unknown, baseUrl: string): Promise<T> {
  return send<T>(path, "POST", body, baseUrl);
}

interface LabCreateInput {
  label: string;
  startingBalance: number;
  currency: string;
  tags?: string[];
  description?: string;
  goal?: string;
}

export const labApi = {
  /** 80.5: create a paper lab account from the Lab's own first-run form. */
  create: async (input: LabCreateInput, baseUrl = ocdBaseUrl()): Promise<LabAccount> => {
    const root = baseUrl.replace(/\/+$/, "");
    const response = await fetch(`${root}/api/accounts`, {
      method: "POST",
      credentials: "include",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        label: input.label,
        platform: "paper",
        mode: "demo",
        startingBalance: input.startingBalance,
        currency: input.currency,
        accounting: "netting",
        tags: input.tags ?? [],
        description: input.description ?? "",
        goal: input.goal ?? "",
      }),
    });
    if (!response.ok) throw await failure(response, "accounts");
    return (await response.json()) as LabAccount;
  },
  list: (baseUrl = ocdBaseUrl()) => get<LabRow[]>("accounts", baseUrl),
  get: (id: string, baseUrl = ocdBaseUrl()) =>
    get<LabDetail>(`accounts/${encodeURIComponent(id)}`, baseUrl),
  /** 52.5: the closing note; the account is read-only afterwards. */
  finish: (id: string, note: string, baseUrl = ocdBaseUrl()) =>
    post<LabAccount>(`${encodeURIComponent(id)}/finish`, { note }, baseUrl),
  /** 52.5: settings into a new account; `goal` carries the goal text over. */
  clone: (id: string, goal: boolean, baseUrl = ocdBaseUrl()) =>
    post<LabAccount>(`${encodeURIComponent(id)}/clone`, { goal }, baseUrl),
  /** 78.3: dated notes on a lab account. */
  addNote: (id: string, body: string, baseUrl = ocdBaseUrl()) =>
    post<LabNote>(`${encodeURIComponent(id)}/notes`, { body }, baseUrl),
  editNote: (id: string, noteId: string, body: string, baseUrl = ocdBaseUrl()) =>
    send<LabNote>(
      `${encodeURIComponent(id)}/notes/${encodeURIComponent(noteId)}`,
      "PATCH",
      { body },
      baseUrl,
    ),
  deleteNote: (id: string, noteId: string, baseUrl = ocdBaseUrl()) =>
    send<{ deleted: true }>(
      `${encodeURIComponent(id)}/notes/${encodeURIComponent(noteId)}`,
      "DELETE",
      undefined,
      baseUrl,
    ),
  /** 78.3: the editable tag list of a lab account. */
  setTags: (id: string, tags: string[], baseUrl = ocdBaseUrl()) =>
    send<LabAccount>(`${encodeURIComponent(id)}`, "PATCH", { tags }, baseUrl),
  /** One account's journal as the 42.x export: markdown (obsidian) or CSV. */
  async export(id: string, format: "obsidian" | "csv", baseUrl = ocdBaseUrl()): Promise<Blob> {
    const response = await fetch(`${baseUrl}/api/journal/export`, {
      method: "POST",
      credentials: "include",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ format, filters: { accounts: id } }),
    });
    if (!response.ok) throw new Error(`ocd: export → ${response.status}`);
    return response.blob();
  },
};

/**
 * `<svg>` geometry for one or more equity curves on one chart: each series is
 * normalized to its own first value, so accounts that started with different
 * balances are comparable. 0 is 100 % of the starting equity.
 */
export interface CurveSeries {
  id: string;
  label: string;
  values: { ts: number; equity: number }[];
  /** The account's starting equity; defaults to its first sample. */
  base?: number;
}

export function curveGeometry(series: CurveSeries[]): {
  width: number;
  height: number;
  lines: { id: string; label: string; points: string; last: number; color: string }[];
  min: number;
} {
  const COLORS = ["#22c55e", "#60a5fa", "#f59e0b", "#f472b6"];
  const usable = series.filter((one) => one.values.length > 0);
  const norms = usable.map((one) => {
    const base = one.base || one.values[0]?.equity || 1;
    return { id: one.id, label: one.label, points: one.values.map((point) => point.equity / base) };
  });
  const all = norms.flatMap((one) => one.points);
  const min = all.length > 0 ? Math.min(...all, 1) : 0.99;
  const max = all.length > 0 ? Math.max(...all, 1) : 1.01;
  const span = max - min || 0.01;
  const width = 100;
  const height = 40;
  return {
    width,
    height,
    min,
    lines: norms.map((one, index) => {
      const points = one.points
        .map((value, at) => {
          const x = one.points.length === 1 ? width : (at / (one.points.length - 1)) * width;
          const y = height - 2 - ((value - min) / span) * (height - 4);
          return `${x.toFixed(2)},${y.toFixed(2)}`;
        })
        .join(" ");
      return {
        id: one.id,
        label: one.label,
        points,
        last: one.points[one.points.length - 1] ?? 1,
        color: COLORS[index % COLORS.length]!,
      };
    }),
  };
}

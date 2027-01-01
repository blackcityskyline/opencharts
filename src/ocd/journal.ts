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
  maeTicks: number | null;
  mfeTicks: number | null;
  maeR: number | null;
  mfeR: number | null;
  pendingContext: boolean;
  session: string | null;
  weekday: number | null;
  setup: string | null;
  rating: number | null;
  starred: boolean;
  source: string;
  /** 78.2: the replay session a paper trade came from. */
  sessionId?: string | null;
  closeTimeUnknown: boolean;
  entryTimeUnknown: boolean;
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
  /** 77.2: join paper and broker rows in the Journal view. */
  includePaper?: boolean;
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
  /** Closed trades the venue never priced, so their net is a guess (70.17). */
  costsUnknown?: number;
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
  previewImport: (csv: string, baseUrl = ocdBaseUrl()) =>
    send<ImportPreview>("import/preview", "POST", { csv }, baseUrl),
  importCsv: (
    body: { csv: string; mapping: ImportMapping; accountId?: string },
    baseUrl = ocdBaseUrl(),
  ) => send<ImportReport>("import", "POST", body, baseUrl),
  detail: (id: string, baseUrl = ocdBaseUrl()) =>
    get<JournalDetail>(`trades/${encodeURIComponent(id)}`, {}, baseUrl),
  patch: (id: string, body: PatchTradeInput, baseUrl = ocdBaseUrl()) =>
    send<JournalDetail>(`trades/${encodeURIComponent(id)}`, "PATCH", body, baseUrl),
  addNote: (id: string, bodyMd: string, baseUrl = ocdBaseUrl()) =>
    send<JournalNote>(`trades/${encodeURIComponent(id)}/notes`, "POST", { bodyMd }, baseUrl),
  deleteNote: (id: string, baseUrl = ocdBaseUrl()) =>
    send<{ ok: true }>(`notes/${encodeURIComponent(id)}`, "DELETE", undefined, baseUrl),
  patchAttachment: (
    id: string,
    body: { caption?: string; pinned?: boolean },
    baseUrl = ocdBaseUrl(),
  ) => send<JournalAttachment>(`attachments/${encodeURIComponent(id)}`, "PATCH", body, baseUrl),
  deleteAttachment: (id: string, baseUrl = ocdBaseUrl()) =>
    send<{ ok: true }>(`attachments/${encodeURIComponent(id)}`, "DELETE", undefined, baseUrl),
  uploadAttachment: async (
    tradeId: string,
    file: Blob,
    baseUrl = ocdBaseUrl(),
  ): Promise<JournalAttachment> => {
    const response = await fetch(
      `${baseUrl}/api/journal/trades/${encodeURIComponent(tradeId)}/attachments`,
      {
        method: "POST",
        credentials: "include",
        headers: { "content-type": file.type || "application/octet-stream" },
        body: file,
      },
    );
    const payload = (await response.json().catch(() => null)) as
      | (JournalAttachment & { error?: { message?: string } })
      | null;
    if (!response.ok) {
      throw new Error(payload?.error?.message ?? `upload → ${response.status}`);
    }
    return payload as JournalAttachment;
  },
};

export interface JournalFill {
  ts: number;
  kind: "entry" | "add" | "partial" | "exit" | string;
  side: "buy" | "sell" | string;
  price: number;
  lots: number;
  gross: number;
  commission: number;
  swap: number;
}

export interface JournalNote {
  id: string;
  ts: number;
  bodyMd: string;
}

export interface JournalAttachment {
  id: string;
  kind: "auto" | "upload" | string;
  tf: string | null;
  takenAt: number | null;
  mime: string;
  bytes: number;
  caption: string | null;
  pinned: boolean;
  fidelity: string;
  url: string;
}

/** `GET /api/journal/trades/:id` — the row, fills, notes and attachments. */
export interface JournalDetail extends JournalTrade {
  viewState: Record<string, unknown> | null;
  fills: JournalFill[];
  notes: JournalNote[];
  attachments: JournalAttachment[];
}

export interface ImportMapping {
  time?: string;
  symbol?: string;
  side?: string;
  lots?: string;
  entry?: string;
  exit?: string;
  closed?: string;
  pnl?: string;
  commission?: string;
}

export interface ImportPreview {
  headers: string[];
  rows: string[][];
  mapping: ImportMapping;
  saved: boolean;
}

export interface ImportRowError {
  row: number;
  message: string;
}

export interface ImportReport {
  imported: number;
  skipped: number;
  failed: number;
  errors: ImportRowError[];
  preset: boolean;
}

export interface PatchTradeInput {
  setup?: string;
  rating?: number;
  starred?: boolean;
  tags?: string[];
}

async function send<T>(
  path: string,
  method: string,
  body?: unknown,
  baseUrl = ocdBaseUrl(),
): Promise<T> {
  const response = await fetch(`${baseUrl}/api/journal/${path}`, {
    method,
    credentials: "include",
    headers: body == null ? undefined : { "content-type": "application/json" },
    body: body == null ? undefined : JSON.stringify(body),
  });
  const payload = (await response.json().catch(() => null)) as
    | (T & { error?: { message?: string } })
    | null;
  if (!response.ok) {
    throw new Error(payload?.error?.message ?? `journal → ${response.status}`);
  }
  return payload as T;
}

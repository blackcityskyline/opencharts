/**
 * Server-backed replay sessions (docs/ROADMAP.md → 78.2).
 *
 * A replay session belongs to a lab account; its revealed bars drive the
 * account's paper ledger with replay time. The client only creates/advances/
 * ends/discards the session; the server owns the book and the trades.
 */

import { ocdBaseUrl } from "./alerts.ts";

export interface ReplaySession {
  id: string;
  accountId: string;
  symbol: string;
  sessionDate: string;
  cursorTimestamp: number | null;
  lastPrice: number | null;
  status: "active" | "ended" | string;
  createdAt: number;
  tradeCount: number;
}

export interface ReplayBarInput {
  t: number;
  o: number;
  h: number;
  l: number;
  c: number;
}

async function call<T>(
  baseUrl: string,
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const headers = new Headers(init.headers);
  if (init.body) headers.set("content-type", "application/json");
  const response = await fetch(`${baseUrl.replace(/\/+$/, "")}/api${path}`, {
    ...init,
    headers,
    credentials: "include",
  });
  const payload = (await response.json().catch(() => null)) as
    | (T & { error?: { message?: string } })
    | null;
  if (!response.ok) {
    throw new Error(payload?.error?.message ?? `replay → ${response.status}`);
  }
  return payload as T;
}

export const replayApi = {
  create: (
    body: {
      accountId: string;
      symbol?: string;
      sessionDate?: string;
      cursorTimestamp?: number;
    },
    baseUrl = ocdBaseUrl(),
  ) =>
    call<ReplaySession>(baseUrl, "/replay/sessions", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  list: (accountId?: string, baseUrl = ocdBaseUrl()) =>
    call<ReplaySession[]>(
      baseUrl,
      `/replay/sessions${accountId ? `?accountId=${encodeURIComponent(accountId)}` : ""}`,
    ),
  patch: (
    id: string,
    patch: {
      cursorTimestamp?: number;
      symbol?: string;
      sessionDate?: string;
      status?: "active" | "ended";
    },
    baseUrl = ocdBaseUrl(),
  ) =>
    call<ReplaySession>(baseUrl, `/replay/sessions/${encodeURIComponent(id)}`, {
      method: "PATCH",
      body: JSON.stringify(patch),
    }),
  bars: (id: string, bars: ReplayBarInput[], baseUrl = ocdBaseUrl()) =>
    call<ReplaySession>(baseUrl, `/replay/sessions/${encodeURIComponent(id)}/bars`, {
      method: "POST",
      body: JSON.stringify({ bars }),
    }),
  end: (id: string, baseUrl = ocdBaseUrl()) =>
    call<ReplaySession>(baseUrl, `/replay/sessions/${encodeURIComponent(id)}/end`, {
      method: "POST",
    }),
  discard: (id: string, baseUrl = ocdBaseUrl()) =>
    call<{ deleted: true; trades: number }>(
      baseUrl,
      `/replay/sessions/${encodeURIComponent(id)}`,
      { method: "DELETE" },
    ),
};

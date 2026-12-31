/**
 * The calls behind the positions panel (docs/ROADMAP.md → 44.8).
 *
 * One function per action, each a single request on the trading routes; the
 * caller refreshes the store afterwards. Sending an `X-OCD-Account` header is
 * what tells the server which account the row belongs to.
 */

import { uid } from "./uid.ts";

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** cTrader's clientOrderId limit is 50; keep the same short shape as orders. */
function actionKey(): string {
  let client = "client";
  try {
    client = sessionStorage.getItem("oc_trading_client") || client;
  } catch {
    // storage blocked: the uid alone is still unique enough
  }
  const nonce = uid().replace(/-/g, "").slice(0, 16);
  return `${client.slice(0, 8)}:${nonce}`;
}

async function call(
  path: string,
  account: string,
  init: RequestInit,
  fetchImpl: FetchLike,
): Promise<void> {
  const response = await fetchImpl(`/api/trading${path}`, {
    credentials: "include",
    ...init,
    headers: {
      ...(init.body ? { "content-type": "application/json" } : {}),
      ...((init.headers ?? {}) as Record<string, string>),
      "x-ocd-account": account,
    },
  });
  if (response.ok) return;
  const payload = (await response.json().catch(() => null)) as { error?: { message?: string } } | null;
  throw new Error(payload?.error?.message ?? `Request failed (${response.status})`);
}

export function closePosition(
  account: string,
  positionId: string,
  lots: number | null,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  return call(
    `/positions/${encodeURIComponent(positionId)}/close`,
    account,
    {
      method: "POST",
      body: JSON.stringify({ ...(lots == null ? {} : { lots }), idempotencyKey: actionKey() }),
    },
    fetchImpl,
  );
}

/** Set or replace the stop/take of an open position. */
export function setProtection(
  account: string,
  positionId: string,
  stop: number | null | undefined,
  take: number | null | undefined,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  const body: Record<string, number | string | boolean> = { idempotencyKey: actionKey() };
  if (stop === null) body.clearStop = true;
  else if (stop != null) body.stop = stop;
  if (take === null) body.clearTake = true;
  else if (take != null) body.take = take;
  return call(
    `/orders/${encodeURIComponent(positionId)}`,
    account,
    { method: "PATCH", body: JSON.stringify(body) },
    fetchImpl,
  );
}

export function moveToBreakEven(
  account: string,
  positionId: string,
  entry: number,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  return setProtection(account, positionId, entry, undefined, fetchImpl);
}

/** Amend a working order's price, lots, stop or take through the server. */
export function modifyOrder(
  account: string,
  orderId: string,
  patch: { price?: number; lots?: number; stop?: number | null; take?: number | null },
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  const body: Record<string, number | string | boolean> = { idempotencyKey: actionKey() };
  if (patch.price != null) body.price = patch.price;
  if (patch.lots != null) body.lots = patch.lots;
  if (patch.stop === null) body.clearStop = true;
  else if (patch.stop != null) body.stop = patch.stop;
  if (patch.take === null) body.clearTake = true;
  else if (patch.take != null) body.take = patch.take;
  return call(
    `/orders/${encodeURIComponent(orderId)}`,
    account,
    { method: "PATCH", body: JSON.stringify(body) },
    fetchImpl,
  );
}

export function cancelOrder(
  account: string,
  orderId: string,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  return call(
    `/orders/${encodeURIComponent(orderId)}`,
    account,
    { method: "DELETE", headers: { "x-idempotency-key": actionKey() } },
    fetchImpl,
  );
}

const DAY_KEY = "oc_trading_day_start";

/** The balance at the start of the day, per account, for the day P&L. */
export function dayStartBalances(
  balances: Record<string, number>,
  now = new Date(),
): Record<string, number> {
  const day = now.toISOString().slice(0, 10);
  let stored: { day?: string; balances?: Record<string, number> } = {};
  try {
    stored = JSON.parse(localStorage.getItem(DAY_KEY) ?? "{}") as typeof stored;
  } catch {
    stored = {};
  }
  if (stored.day !== day || !stored.balances) {
    stored = { day, balances: { ...balances } };
    try {
      localStorage.setItem(DAY_KEY, JSON.stringify(stored));
    } catch {
      // Blocked storage: today's start equals the live balance.
    }
    return { ...balances };
  }
  for (const [account, balance] of Object.entries(balances)) {
    if (stored.balances[account] == null) stored.balances[account] = balance;
  }
  return stored.balances;
}

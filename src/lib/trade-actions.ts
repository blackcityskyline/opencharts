/**
 * Sending a staged trade (docs/ROADMAP.md → 44.7).
 *
 * The magic entry hands its intent here. Sizing runs for every selected
 * account, the owner confirms when there is more than one or the setting asks,
 * and the results come back per account: a refusal is reported next to the
 * accepted legs instead of hiding them.
 */

import { toast } from "../services/toast.ts";
import { readTradingPrefs } from "./trading-prefs.ts";
import { tradingStore } from "./trading-store.ts";
import { getTradeConfig, getTradeState } from "./trade-session.ts";
import { sendLegs, sizeLegs, type SendResult, type SizedLeg, type TargetAccount } from "./trade-send.ts";
import type { OrderIntent } from "./trade-tool.ts";
import { uid } from "./uid.ts";
import type { TradePlan } from "./trade-plan.ts";

const CLIENT_KEY = "oc_trading_client";

/** This tab, remembered for the audit row 42.9 can read. */
export function clientId(): string {
  try {
    const stored = window.sessionStorage.getItem(CLIENT_KEY);
    if (stored) return stored;
    const id = uid();
    window.sessionStorage.setItem(CLIENT_KEY, id);
    return id;
  } catch {
    return uid();
  }
}

export interface PendingSend {
  symbol: string;
  intent: OrderIntent;
  legs: SizedLeg[];
  plan?: TradePlan;
}

let pending: PendingSend | null = null;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

export function subscribeSend(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getPendingSend(): PendingSend | null {
  return pending;
}

function targets(): TargetAccount[] {
  const state = tradingStore.getState();
  return state.selected.map((id) => {
    const account = state.accounts.find((row) => row.id === id);
    const balance = state.balances[id];
    return {
      id,
      label: account?.label ?? id,
      balance: balance?.balance ?? 0,
      equity: balance?.equity ?? balance?.balance ?? 0,
    };
  });
}

function report(results: SendResult[]): void {
  for (const result of results) {
    if (result.ok) toast.success(`Order placed — ${result.label}`, result.message);
    else toast.error(`Order refused — ${result.label}`, result.message);
  }
}

/** The magic entry calls this when its reducer reaches `ready`. */
export async function requestTrade(intent: OrderIntent, symbol: string): Promise<void> {
  const config = getTradeConfig();
  const state = getTradeState();
  if (!config) return;
  const legs = sizeLegs(intent, config.lastPrice, targets(), state.risk, config.spec, config.accountCurrency);
  const prefs = readTradingPrefs();
  const plan = config.plan;
  if (legs.length > 1 || prefs.confirm) {
    pending = { symbol, intent, legs, ...(plan ? { plan } : {}) };
    notify();
    return;
  }
  pending = null;
  notify();
  report(await sendLegs("", clientId(), symbol, intent, legs, fetch, plan));
}

export async function confirmSend(): Promise<void> {
  const send = pending;
  pending = null;
  notify();
  if (!send) return;
  report(await sendLegs("", clientId(), send.symbol, send.intent, send.legs, fetch, send.plan));
}

export function cancelSend(): void {
  pending = null;
  notify();
}

/** `PATCH /api/trading/orders/:id` for a drag on the chart. */
export async function modifyLeg(
  account: string,
  id: string,
  patch: Record<string, number>,
  fetchImpl: typeof fetch = fetch,
): Promise<void> {
  const response = await fetchImpl(`/api/trading/orders/${encodeURIComponent(id)}`, {
    method: "PATCH",
    credentials: "include",
    headers: { "content-type": "application/json", "x-ocd-account": account },
    body: JSON.stringify(patch),
  });
  if (response.ok) return;
  const payload = (await response.json().catch(() => null)) as { error?: { message?: string } } | null;
  throw new Error(payload?.error?.message ?? `Request failed (${response.status})`);
}

/**
 * Sending a staged trade (docs/ROADMAP.md → 44.7).
 *
 * The magic entry hands its intent here. Sizing runs for every selected
 * account, the owner confirms when there is more than one or the setting asks,
 * and the results come back per account: a refusal is reported next to the
 * accepted legs instead of hiding them.
 */

import { toast } from "../services/toast.ts";
import { api } from "../services/api.ts";
import { useTradingStore } from "../services/store.tsx";
import { useReplayPaperStore } from "../pages/trading/replay-paper.ts";
import { closePosition, setProtection, type FetchLike } from "./position-actions.ts";
import { tradingStore } from "./trading-store.ts";
import { getLabTradeTarget } from "./lab-trading-store.ts";
import { ocdBaseUrl } from "../ocd/alerts.ts";
import { getTradeConfig, getTradeState } from "./trade-session.ts";
import {
  sendLegs,
  sizeLegs,
  type SendIntent,
  type SendResult,
  type SizedLeg,
  type TargetAccount,
} from "./trade-send.ts";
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

interface PendingSend {
  symbol: string;
  intent: OrderIntent;
  legs: SizedLeg[];
  sendId: string;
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
  // 78.4: inside the Lab the magic entry always targets the lab account.
  const lab = getLabTradeTarget();
  if (lab) {
    return [
      {
        id: lab.id,
        label: lab.label,
        balance: lab.balance,
        equity: lab.equity,
      },
    ];
  }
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

interface PendingUnprotected {
  account: string;
  label: string;
  symbol: string;
  positionId: string;
  stop: number | null;
  take: number | null;
  reason: string | null;
}

let unprotected: PendingUnprotected[] = [];
const unprotectedListeners = new Set<() => void>();

function notifyUnprotected(): void {
  for (const listener of [...unprotectedListeners]) listener();
}

export function subscribeUnprotected(listener: () => void): () => void {
  unprotectedListeners.add(listener);
  return () => unprotectedListeners.delete(listener);
}

export function getUnprotectedFills(): PendingUnprotected[] {
  return unprotected;
}

export function clearUnprotectedFills(): void {
  if (unprotected.length === 0) return;
  unprotected = [];
  notifyUnprotected();
}

function removeUnprotected(account: string, positionId: string): void {
  const next = unprotected.filter(
    (row) => row.account !== account || row.positionId !== positionId,
  );
  if (next.length === unprotected.length) return;
  unprotected = next;
  notifyUnprotected();
}

/** Remember an unprotected fill the UI must offer to protect or close. */
export function trackUnprotected(
  result: SendResult,
  symbol: string,
  intent: Pick<SendIntent, "stop" | "take">,
): void {
  if (!result.unprotected) return;
  const { positionId, reason } = result.unprotected;
  if (unprotected.some((row) => row.account === result.account && row.positionId === positionId)) {
    return;
  }
  unprotected = [
    ...unprotected,
    {
      account: result.account,
      label: result.label,
      symbol,
      positionId,
      stop: intent.stop ?? null,
      take: intent.take ?? null,
      reason,
    },
  ];
  notifyUnprotected();
}

export function report(results: SendResult[], symbol: string, intent: SendIntent): void {
  for (const result of results) {
    if (result.ok && result.unprotected) {
      trackUnprotected(result, symbol, intent);
      toast.warning(
        `Open without protection — ${result.label}`,
        `Position ${result.unprotected.positionId} is open without protection.`,
      );
    } else if (result.ok) {
      toast.success(`Order placed — ${result.label}`, result.message);
    } else {
      toast.error(`Order refused — ${result.label}`, result.message);
    }
  }
}

/** Retry the originally intended stop/take on a naked position. */
export async function protectUnprotected(
  fill: PendingUnprotected,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  if (useTradingStore.getState().isReplaying) {
    toast.info("Replay", "Live protection is disabled during replay");
    return;
  }
  await setProtection(fill.account, fill.positionId, fill.stop, fill.take, fetchImpl);
  removeUnprotected(fill.account, fill.positionId);
  toast.success(`Protection set — ${fill.label}`, `Position ${fill.positionId} is protected.`);
  await tradingStore.resync();
}

/** Close an unprotected position from the prompt. */
export async function closeUnprotected(
  fill: PendingUnprotected,
  fetchImpl: FetchLike = fetch,
): Promise<void> {
  if (useTradingStore.getState().isReplaying) {
    toast.info("Replay", "Live closes are disabled during replay");
    return;
  }
  await closePosition(fill.account, fill.positionId, null, fetchImpl);
  removeUnprotected(fill.account, fill.positionId);
  toast.success(`Position closed — ${fill.label}`, `Position ${fill.positionId} is closed.`);
  await tradingStore.resync();
}

/** The magic entry calls this when its reducer reaches `ready`. */
export async function requestTrade(intent: OrderIntent, symbol: string): Promise<void> {
  const config = getTradeConfig();
  const state = getTradeState();
  if (!config) return;
  const legs = sizeLegs(intent, config.lastPrice, targets(), state.risk, config.spec, config.accountCurrency);
  const plan = config.plan;
  // 61.15: a chart price click always opens the preview; no click sends alone.
  pending = { symbol, intent, legs, sendId: uid(), ...(plan ? { plan } : {}) };
  notify();
}

export async function confirmSend(): Promise<void> {
  const send = pending;
  pending = null;
  notify();
  if (!send) return;
  const lab = getLabTradeTarget();
  if (lab) {
    const legs = send.legs.filter((leg) => leg.account === lab.id);
    if (legs.length === 0) {
      toast.error("Order Failed", "This preview belongs to another workspace");
      return;
    }
    const results = await sendLegs(
      ocdBaseUrl(),
      clientId(),
      send.symbol,
      send.intent,
      legs,
      fetch,
      send.plan,
      send.sendId,
    );
    report(results, send.symbol, send.intent);
    return;
  }
  const brokerSelected = new Set(tradingStore.getState().selected);
  const allowed = send.legs.filter((leg) => brokerSelected.has(leg.account));
  if (allowed.length === 0) {
    toast.error("Order Failed", "This preview belongs to another workspace");
    return;
  }
  if (useTradingStore.getState().isReplaying) {
    const price = getTradeConfig()?.lastPrice;
    const timeMs = useTradingStore.getState().replayCursorTimestamp ?? Date.now();
    if (price == null || !(price > 0)) {
      toast.error("Order Failed", "Replay has not revealed a price yet");
      return;
    }
    const legs = send.legs.filter((leg) => !leg.error && leg.lots > 0);
    if (legs.length === 0) {
      toast.error("Order Failed", "No replay paper leg is valid");
      return;
    }
    let placed = 0;
    for (const leg of legs) {
      const result = useReplayPaperStore.getState().place(
        {
          accountId: leg.account,
          symbol: send.symbol,
          side: send.intent.side === "long" ? "BUY" : "SELL",
          type: send.intent.type === "limit" ? "LIMIT" : send.intent.type === "stop" ? "STOP" : "MARKET",
          quantity: leg.lots,
          ...(send.intent.entry != null ? { price: send.intent.entry } : {}),
          ...(send.intent.stop != null ? { stopPrice: send.intent.stop } : {}),
          ...(send.intent.take != null ? { takeProfit: send.intent.take } : {}),
        },
        price,
        timeMs,
      );
      if (result.ok) placed += 1;
      else toast.error("Order Failed", result.error);
    }
    if (placed > 0) toast.success("Paper Order Filled", `${send.symbol} @ ${price}`);
    return;
  }
  const results = await sendLegs(
    ocdBaseUrl(),
    clientId(),
    send.symbol,
    send.intent,
    allowed,
    fetch,
    send.plan,
    send.sendId,
  );
  report(results, send.symbol, send.intent);
  if (results.length > 0 && results.every((result) => !result.ok)) {
    pending = send;
    notify();
    return;
  }
  const config = getTradeConfig();
  const entryPrice = send.intent.entry ?? config?.lastPrice;
  await Promise.all(
    results
      .filter((result) => result.ok)
      .map((result) =>
        api
          .createJournalEntry({
            accountId: result.account,
            symbolName: send.symbol,
            side: send.intent.side === "long" ? "BUY" : "SELL",
            ...(entryPrice != null && Number.isFinite(entryPrice) ? { entryPrice } : {}),
            tags: ["confirm"],
            notes: "Order sent after Confirm (chart)",
          })
          .catch(() => {
            // The order is already sent; never turn a journal write into a retry.
          }),
      ),
  );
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
  if (useTradingStore.getState().isReplaying) {
    throw new Error("Modifying a position is unavailable during replay");
  }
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

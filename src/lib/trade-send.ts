/**
 * Sending a staged trade (docs/ROADMAP.md → 44.7).
 *
 * One set of lines, one size per selected account: balance and equity are the
 * account's own, the contract spec is the symbol's, and the risk is the bar's
 * setting. A refused account is reported beside the accepted ones — a failure
 * never hides its neighbours.
 */

import { sizePosition, type InstrumentSpec, type SizingRisk } from "./sizing.ts";
import type { OrderIntent } from "./trade-tool.ts";
import type { TradePlan } from "./trade-plan.ts";
import { uid } from "./uid.ts";

export interface TargetAccount {
  id: string;
  label: string;
  balance: number;
  equity: number;
  /** A per-account override (a multiplier or a different %) when the owner set one. */
  risk?: SizingRisk;
}

export interface SizedLeg {
  account: string;
  label: string;
  lots: number;
  riskAmount: number;
  actualRisk: number;
  /** Set when this account cannot take the trade at all. */
  error: string | null;
}

/** Size the same lines for every selected account. */
export function sizeLegs(
  intent: OrderIntent,
  lastPrice: number,
  accounts: TargetAccount[],
  risk: SizingRisk,
  spec: InstrumentSpec,
  currency = "USD",
): SizedLeg[] {
  const entry = intent.entry ?? lastPrice;
  return accounts.map((account) => {
    const sized = sizePosition({
      risk: account.risk ?? risk,
      balance: account.balance,
      equity: account.equity,
      accountCurrency: currency,
      entry,
      stop: intent.stop,
      ...(intent.take != null ? { take: intent.take } : {}),
      spec,
    });
    if (!sized.ok) {
      return {
        account: account.id,
        label: account.label,
        lots: 0,
        riskAmount: 0,
        actualRisk: 0,
        error: sized.error,
      };
    }
    return {
      account: account.id,
      label: account.label,
      lots: sized.lots,
      riskAmount: sized.riskAmount,
      actualRisk: sized.actualRisk,
      error: null,
    };
  });
}

export interface UnprotectedFill {
  positionId: string;
  reason: string | null;
}

export interface SendResult {
  account: string;
  label: string;
  ok: boolean;
  message: string;
  /** Set when the order filled but its stop/take could not be set. */
  unprotected?: UnprotectedFill;
}

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** The ticket's protection levels are optional; the chart's staged intent has a stop. */
export type SendIntent = Omit<OrderIntent, "stop"> & { stop?: number };

/**
 * `POST /api/trading/orders` per leg. The idempotency key stays short enough
 * for cTrader's 50-character `clientOrderId`: an 8-character client prefix, a
 * 16-character nonce and the leg index. `sendId` lets a retry of the same send
 * reuse the same keys; `client` is the tab that placed it, which the audit row
 * keeps for 42.9.
 */
export async function sendLegs(
  baseUrl: string,
  client: string,
  symbol: string,
  intent: SendIntent,
  legs: SizedLeg[],
  fetchImpl: FetchLike = fetch,
  plan?: TradePlan,
  sendId?: string,
): Promise<SendResult[]> {
  const root = baseUrl.replace(/\/+$/, "");
  const nonce = (sendId ?? uid()).replace(/-/g, "").slice(0, 16);
  const keyBase = `${client.slice(0, 8)}:${nonce}`;
  return Promise.all(
    legs.map(async (leg, index): Promise<SendResult> => {
      if (leg.error) {
        return { account: leg.account, label: leg.label, ok: false, message: leg.error };
      }
      const body = {
        idempotencyKey: `${keyBase}:${index}`,
        symbol,
        side: intent.side === "long" ? "buy" : "sell",
        kind: intent.type,
        lots: leg.lots,
        ...(intent.entry != null ? { price: intent.entry } : {}),
        ...(intent.stop != null ? { stop: intent.stop } : {}),
        ...(intent.take != null ? { take: intent.take } : {}),
        ...(plan ? { plan } : {}),
      };
      try {
        const response = await fetchImpl(`${root}/api/trading/orders`, {
          method: "POST",
          credentials: "include",
          headers: {
            "content-type": "application/json",
            "x-ocd-account": leg.account,
            "x-ocd-client": client,
          },
          body: JSON.stringify(body),
        });
        const payload = (await response.json().catch(() => null)) as
          | {
              order?: {
                warning?: unknown;
                position_id?: unknown;
                warning_reason?: unknown;
              };
              error?: { message?: string };
            }
          | null;
        if (!response.ok) {
          return {
            account: leg.account,
            label: leg.label,
            ok: false,
            message: payload?.error?.message ?? `Request failed (${response.status})`,
          };
        }
        const order = payload?.order;
        if (typeof order?.warning === "string") {
          if (typeof order.position_id === "string") {
            return {
              account: leg.account,
              label: leg.label,
              ok: true,
              message: order.warning,
              unprotected: {
                positionId: order.position_id,
                reason:
                  typeof order.warning_reason === "string" ? order.warning_reason : null,
              },
            };
          }
          return { account: leg.account, label: leg.label, ok: true, message: order.warning };
        }
        return { account: leg.account, label: leg.label, ok: true, message: "placed" };
      } catch (error) {
        return {
          account: leg.account,
          label: leg.label,
          ok: false,
          message: error instanceof Error ? error.message : String(error),
        };
      }
    }),
  );
}

/** One leg through the same route and idempotency key as every other sender. */
export async function sendLeg(
  baseUrl: string,
  client: string,
  symbol: string,
  intent: SendIntent,
  leg: SizedLeg,
  fetchImpl: FetchLike = fetch,
  plan?: TradePlan,
  sendId?: string,
): Promise<SendResult> {
  const [result] = await sendLegs(
    baseUrl,
    client,
    symbol,
    intent,
    [leg],
    fetchImpl,
    plan,
    sendId,
  );
  return result ?? { account: leg.account, label: leg.label, ok: false, message: "order was not sent" };
}

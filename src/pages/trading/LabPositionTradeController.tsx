/**
 * Hands the chart's position-tool drawings to a lab account (78.4).
 *
 * "Use as trade" places a limit/stop order at the tool's entry; "Fill now"
 * sends a market order. The controller watches the drawing while armed and
 * after the fill so a dragged line patches the working order or the position's
 * protective levels, and follows the server until the trade closes at SL/TP
 * (showing the result in R). It only ever names the selected lab account.
 */

import { useCallback, useEffect, useRef } from "react";
import type { DrawingLine } from "./constants.ts";
import type { Symbol } from "../../services/schemas.ts";
import type { LabDetail } from "../../ocd/lab.ts";
import { journalApi, type JournalTrade } from "../../ocd/journal.ts";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import { uid } from "../../lib/uid.ts";
import {
  LAB_POSITION_ACTION_EVENT,
  LAB_POSITION_REFRESH_EVENT,
  sizeLabPositionTool,
  type LabPositionActionDetail,
} from "../../lib/lab-position-trade.ts";
import type { SizingRisk } from "../../lib/sizing.ts";

export interface LabPositionTradeControllerProps {
  accountId: string | null;
  symbol: string;
  marketPrice: number | null;
  symbolInfo?: Symbol | null;
  drawings: DrawingLine[];
  onUpdateDrawing: (drawing: DrawingLine) => void;
  baseUrl?: string;
}

function changed(current: DrawingLine, patch: Partial<DrawingLine>): boolean {
  return (Object.keys(patch) as Array<keyof DrawingLine>).some(
    (key) => current[key] !== patch[key],
  );
}

function riskOf(drawing: DrawingLine): SizingRisk {
  if (drawing.riskKind === "amount") {
    return { kind: "amount", value: drawing.riskValue ?? 100, base: "balance" };
  }
  return {
    kind: "percent",
    value: drawing.riskValue ?? drawing.riskPct ?? 1,
    base: "balance",
  };
}

function sideOf(drawing: DrawingLine): "buy" | "sell" {
  if (drawing.side === "long" || drawing.side === "short") {
    return drawing.side === "short" ? "sell" : "buy";
  }
  return (drawing.stopPrice as number) < drawing.price ? "buy" : "sell";
}

export function LabPositionTradeController({
  accountId,
  symbol,
  marketPrice,
  symbolInfo,
  drawings,
  onUpdateDrawing,
  baseUrl = ocdBaseUrl(),
}: LabPositionTradeControllerProps) {
  const drawingsRef = useRef(drawings);
  const marketPriceRef = useRef(marketPrice);
  const symbolRef = useRef(symbol);
  const symbolInfoRef = useRef(symbolInfo);
  const accountRef = useRef(accountId);
  const updateRef = useRef(onUpdateDrawing);
  const sentRef = useRef<Record<string, string>>({});
  const busyRef = useRef(false);
  const detailRef = useRef<LabDetail | null>(null);
  const armedRef = useRef<Record<string, { orderId: string; accountId: string }>>({});

  useEffect(() => {
    drawingsRef.current = drawings;
    marketPriceRef.current = marketPrice;
    symbolRef.current = symbol;
    symbolInfoRef.current = symbolInfo;
    accountRef.current = accountId;
    updateRef.current = onUpdateDrawing;
  }, [drawings, marketPrice, symbol, symbolInfo, accountId, onUpdateDrawing]);

  const root = baseUrl.replace(/\/+$/, "");

  const loadDetail = useCallback(async (): Promise<LabDetail | null> => {
    const id = accountRef.current;
    if (!id || import.meta.env.VITE_OCD !== "1") return null;
    const response = await fetch(`${root}/api/lab/accounts/${encodeURIComponent(id)}`, {
      credentials: "include",
    });
    if (!response.ok) return null;
    const detail = (await response.json()) as LabDetail;
    detailRef.current = detail;
    return detail;
  }, [root]);

  const loadTrades = useCallback(async (): Promise<JournalTrade[]> => {
    const id = accountRef.current;
    if (!id) return [];
    return journalApi
      .list({ accounts: id, limit: 50 }, baseUrl)
      .then((answer) => answer.trades)
      .catch(() => [] as JournalTrade[]);
  }, [baseUrl]);

  const updateDrawing = useCallback((id: string, patch: Partial<DrawingLine>) => {
    const latest = drawingsRef.current.find((row) => row.id === id);
    if (!latest || !changed(latest, patch)) return;
    const next = { ...latest, ...patch };
    drawingsRef.current = drawingsRef.current.map((row) => (row.id === id ? next : row));
    updateRef.current(next);
  }, []);

  const syncDrawings = useCallback(async () => {
    if (busyRef.current || import.meta.env.VITE_OCD !== "1") return;
    const id = accountRef.current;
    if (!id) return;
    busyRef.current = true;
    try {
      const detail = await loadDetail();
      if (!detail) return;
      let trades: JournalTrade[] | null = null;
      const tradesOnce = async () => {
        if (!trades) trades = await loadTrades();
        return trades;
      };
      const chartSymbol = symbolRef.current;
      for (const drawing of [...drawingsRef.current]) {
        if (
          drawing.type !== "position" ||
          drawing.tradeAccountId !== id ||
          !drawing.tradeState ||
          drawing.tradeState === "drawn"
        ) {
          continue;
        }
        const sell = sideOf(drawing) === "sell";
        if (drawing.tradeState === "armed" && drawing.tradeOrderId) {
          const order = (detail.orders ?? []).find((row) => row.id === drawing.tradeOrderId);
          if (!order || order.status === "working" || order.status === "new") continue;
          if (order.status === "filled") {
            const position = detail.positions.find(
              (row) => row.symbol === chartSymbol && (sell ? row.side === "sell" : row.side === "buy"),
            );
            let journalId = drawing.tradeJournalId;
            if (!journalId && position) {
              const closedOrOpen = await tradesOnce();
              journalId = closedOrOpen.find(
                (trade) =>
                  trade.symbol === chartSymbol &&
                  (sell ? trade.side === "sell" : trade.side === "buy") &&
                  trade.status === "open" &&
                  Math.abs(trade.entryAvg - position.entry) <=
                    Math.max(Math.abs(position.entry) * 0.002, 1e-6),
              )?.id;
            }
            updateDrawing(drawing.id, {
              tradeState: "filled",
              ...(position ? { tradePositionId: position.id } : {}),
              ...(journalId ? { tradeJournalId: journalId } : {}),
              lots: order.lots,
              tradeError: undefined,
            });
          } else if (order.status === "cancelled" || order.status === "rejected") {
            updateDrawing(drawing.id, {
              tradeState: "drawn",
              tradeOrderId: undefined,
              tradeError: `order ${order.status}`,
            });
          }
          continue;
        }
        if (drawing.tradeState === "filled") {
          const position = drawing.tradePositionId
            ? detail.positions.find((row) => row.id === drawing.tradePositionId)
            : detail.positions.find(
                (row) =>
                  row.symbol === chartSymbol && (sell ? row.side === "sell" : row.side === "buy"),
              );
          if (position) {
            if (!drawing.tradePositionId || !drawing.tradeJournalId) {
              const list = await tradesOnce();
              const journalId =
                drawing.tradeJournalId ??
                list.find(
                  (trade) =>
                    trade.symbol === chartSymbol &&
                    (sell ? trade.side === "sell" : trade.side === "buy") &&
                    trade.status === "open" &&
                    Math.abs(trade.entryAvg - position.entry) <=
                      Math.max(Math.abs(position.entry) * 0.002, 1e-6),
                )?.id;
              updateDrawing(drawing.id, {
                tradeState: "filled",
                tradePositionId: position.id,
                ...(journalId ? { tradeJournalId: journalId } : {}),
              });
            }
            continue;
          }
          const list = await tradesOnce();
          const closed = list.find((trade) => {
            if (
              trade.status !== "closed" ||
              trade.symbol !== chartSymbol ||
              (sell ? trade.side !== "sell" : trade.side !== "buy")
            ) {
              return false;
            }
            if (drawing.tradeJournalId) return trade.id === drawing.tradeJournalId;
            const entry = drawing.tradeEntryPrice ?? drawing.price;
            const tolerance = Math.max(Math.abs(entry) * 0.005, 1e-6);
            return Math.abs(trade.entryAvg - entry) <= tolerance;
          });
          if (closed) {
            updateDrawing(drawing.id, {
              tradeState: "closed",
              tradeJournalId: closed.id,
              tradeResultR: closed.rMultiple ?? undefined,
              exitPrice: closed.exitAvg ?? undefined,
            });
          }
        }
      }
    } finally {
      busyRef.current = false;
    }
  }, [loadDetail, loadTrades, updateDrawing]);

  const applyAction = useCallback(
    async (action: LabPositionActionDetail) => {
      const id = accountRef.current;
      if (!id || import.meta.env.VITE_OCD !== "1") return;
      const drawing = drawingsRef.current.find((row) => row.id === action.drawingId);
      const price = marketPriceRef.current;
      if (!drawing || drawing.type !== "position") return;
      if (drawing.tradeState === "filled" || drawing.tradeState === "closed") return;
      if (action.mode === "arm" && drawing.tradeState === "armed") return;
      if (price == null || !(price > 0)) {
        updateDrawing(drawing.id, { tradeError: "the chart has no price yet" });
        return;
      }
      const lab = await loadDetail();
      if (!lab) return;
      const info = symbolInfoRef.current;
      if (!info) {
        updateDrawing(drawing.id, { tradeError: "the symbol has no spec" });
        return;
      }
      const sized = sizeLabPositionTool({
        drawing,
        mode: action.mode,
        marketPrice: price,
        balance: lab.balance,
        equity: lab.equity,
        accountCurrency: lab.currency ?? "USD",
        spec: {
          tickSize: info.tickSize,
          tickValue: info.tickValue,
          lotStep: 0.01,
          minLot: 0.01,
          maxLot: 100,
        },
        risk: riskOf(drawing),
      });
      if (!sized.ok) {
        updateDrawing(drawing.id, { tradeError: sized.error });
        return;
      }
      // Fill now replaces an armed working order instead of leaving it behind.
      if (action.mode === "fillNow" && drawing.tradeState === "armed" && drawing.tradeOrderId) {
        await fetch(`${root}/api/trading/orders/${encodeURIComponent(drawing.tradeOrderId)}`, {
          method: "DELETE",
          credentials: "include",
          headers: { "x-ocd-account": id },
        }).catch(() => null);
      }
      const side = sized.order.side === "long" ? "buy" : "sell";
      const body = {
        idempotencyKey: `lab-pos:${uid().replace(/-/g, "").slice(0, 24)}`,
        symbol: symbolRef.current,
        side,
        kind: sized.order.kind,
        lots: sized.lots,
        ...(sized.order.kind !== "market" ? { price: sized.order.entry } : {}),
        stop: sized.order.stop,
        ...(sized.order.take != null ? { take: sized.order.take } : {}),
      };
      try {
        const response = await fetch(`${root}/api/trading/orders`, {
          method: "POST",
          credentials: "include",
          headers: {
            "content-type": "application/json",
            "x-ocd-account": id,
          },
          body: JSON.stringify(body),
        });
        const payload = (await response.json().catch(() => null)) as
          | {
              order?: { order_id?: string; orderId?: string; id?: string; status?: string };
              error?: { message?: string };
            }
          | null;
        if (!response.ok) {
          throw new Error(payload?.error?.message ?? `order failed (${response.status})`);
        }
        const orderId = payload?.order?.order_id ?? payload?.order?.orderId ?? payload?.order?.id;
        const filled = sized.order.kind === "market";
        updateDrawing(drawing.id, {
          tradeState: filled ? "filled" : "armed",
          side: sized.order.side,
          ...(orderId ? { tradeOrderId: orderId } : {}),
          tradeAccountId: id,
          tradeError: undefined,
          lots: sized.lots,
          riskMoney: sized.actualRisk,
          rewardMoney: sized.rr != null ? sized.actualRisk * sized.rr : undefined,
          tradePlacedAt: Math.floor(Date.now() / 1000),
          tradeEntryPrice: sized.order.entry,
        });
        sentRef.current[drawing.id] = JSON.stringify({
          stop: sized.order.stop,
          ...(sized.order.take != null ? { take: sized.order.take } : {}),
          ...(!filled ? { price: sized.order.entry, lots: sized.lots } : {}),
        });
        window.dispatchEvent(new Event(LAB_POSITION_REFRESH_EVENT));
        await syncDrawings();
      } catch (problem) {
        updateDrawing(drawing.id, {
          tradeError: problem instanceof Error ? problem.message : "the order was refused",
        });
      }
    },
    [loadDetail, root, syncDrawings, updateDrawing],
  );

  useEffect(() => {
    const onAction = (event: Event) => {
      const detail = (event as CustomEvent<LabPositionActionDetail>).detail;
      if (!detail) return;
      void applyAction(detail);
    };
    window.addEventListener(LAB_POSITION_ACTION_EVENT, onAction);
    return () => window.removeEventListener(LAB_POSITION_ACTION_EVENT, onAction);
  }, [applyAction]);

  useEffect(() => {
    if (!accountId || import.meta.env.VITE_OCD !== "1") return;
    const refresh = () => void syncDrawings();
    refresh();
    const timer = window.setInterval(refresh, 2_000);
    window.addEventListener(LAB_POSITION_REFRESH_EVENT, refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener(LAB_POSITION_REFRESH_EVENT, refresh);
    };
  }, [accountId, syncDrawings]);

  // Dragged lines: armed modifies the working order (and resizes its lot);
  // filled modifies the position's protective levels only.
  useEffect(() => {
    if (import.meta.env.VITE_OCD !== "1") return;
    for (const drawing of drawings) {
      if (
        drawing.type !== "position" ||
        !drawing.tradeAccountId ||
        (drawing.tradeState !== "armed" && drawing.tradeState !== "filled")
      ) {
        continue;
      }
      const target =
        drawing.tradeState === "armed" ? drawing.tradeOrderId : drawing.tradePositionId;
      if (!target || drawing.stopPrice == null || !Number.isFinite(drawing.stopPrice)) continue;
      const payload: Record<string, number> = {
        stop: drawing.stopPrice,
        ...(drawing.targetPrice != null && Number.isFinite(drawing.targetPrice)
          ? { take: drawing.targetPrice }
          : {}),
      };
      if (drawing.tradeState === "armed") {
        if (!Number.isFinite(drawing.price)) continue;
        payload.price = drawing.price;
        const info = symbolInfoRef.current;
        const lab = detailRef.current;
        const price = marketPriceRef.current;
        if (info && lab && price != null && price > 0) {
          const sized = sizeLabPositionTool({
            drawing,
            mode: "arm",
            marketPrice: price,
            balance: lab.balance,
            equity: lab.equity,
            accountCurrency: lab.currency ?? "USD",
            spec: {
              tickSize: info.tickSize,
              tickValue: info.tickValue,
              lotStep: 0.01,
              minLot: 0.01,
              maxLot: 100,
            },
            risk: riskOf(drawing),
          });
          if (sized.ok) payload.lots = sized.lots;
        }
      }
      const signature = JSON.stringify(payload);
      const previous = sentRef.current[drawing.id];
      if (previous === undefined) {
        sentRef.current[drawing.id] = signature;
        continue;
      }
      if (previous === signature) continue;
      sentRef.current[drawing.id] = signature;
      void fetch(
        `${root}/api/trading/orders/${encodeURIComponent(target)}`,
        {
          method: "PATCH",
          credentials: "include",
          headers: {
            "content-type": "application/json",
            "x-ocd-account": drawing.tradeAccountId,
          },
          body: JSON.stringify(payload),
        },
      )
        .then(async (response) => {
          if (response.ok) return;
          const body = (await response.json().catch(() => null)) as
            | { error?: { message?: string } }
            | null;
          updateDrawing(drawing.id, {
            tradeError: body?.error?.message ?? `modify failed (${response.status})`,
          });
        })
        .catch(() => null);
    }
  }, [drawings, root, updateDrawing]);

  // Deleting a drawing that still has a working order cancels that order.
  useEffect(() => {
    if (import.meta.env.VITE_OCD !== "1") return;
    const next: Record<string, { orderId: string; accountId: string }> = {};
    for (const drawing of drawings) {
      if (
        drawing.type === "position" &&
        drawing.tradeState === "armed" &&
        drawing.tradeOrderId &&
        drawing.tradeAccountId
      ) {
        next[drawing.id] = {
          orderId: drawing.tradeOrderId,
          accountId: drawing.tradeAccountId,
        };
      }
    }
    for (const [drawingId, previous] of Object.entries(armedRef.current)) {
      if (drawings.some((drawing) => drawing.id === drawingId)) continue;
      void fetch(
        `${root}/api/trading/orders/${encodeURIComponent(previous.orderId)}`,
        {
          method: "DELETE",
          credentials: "include",
          headers: { "x-ocd-account": previous.accountId },
        },
      ).catch(() => null);
      delete sentRef.current[drawingId];
    }
    armedRef.current = next;
  }, [drawings, root]);

  return null;
}

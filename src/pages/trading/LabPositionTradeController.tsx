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
import { uid } from "../../lib/uid.ts";
import {
  LAB_POSITION_ACTION_EVENT,
  LAB_POSITION_REFRESH_EVENT,
  sizeLabPositionTool,
  type LabPositionActionDetail,
} from "../../lib/lab-position-trade.ts";
import { journalApi, type JournalTrade } from "../../ocd/journal.ts";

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

export function LabPositionTradeController({
  accountId,
  symbol,
  marketPrice,
  symbolInfo,
  drawings,
  onUpdateDrawing,
  baseUrl = "",
}: LabPositionTradeControllerProps) {
  const drawingsRef = useRef(drawings);
  const marketPriceRef = useRef(marketPrice);
  const symbolRef = useRef(symbol);
  const symbolInfoRef = useRef(symbolInfo);
  const accountRef = useRef(accountId);
  const updateRef = useRef(onUpdateDrawing);
  const sentRef = useRef<Record<string, string>>({});
  const busyRef = useRef(false);
  useEffect(() => {
    drawingsRef.current = drawings;
    marketPriceRef.current = marketPrice;
    symbolRef.current = symbol;
    symbolInfoRef.current = symbolInfo;
    accountRef.current = accountId;
    updateRef.current = onUpdateDrawing;
  }, [drawings, marketPrice, symbol, symbolInfo, accountId, onUpdateDrawing]);

  const loadDetail = useCallback(async (): Promise<LabDetail | null> => {
    const id = accountRef.current;
    if (!id || import.meta.env.VITE_OCD !== "1") return null;
    const response = await fetch(
      `${baseUrl.replace(/\/+$/, "")}/api/lab/accounts/${encodeURIComponent(id)}`,
      { credentials: "include" },
    );
    if (!response.ok) return null;
    return (await response.json()) as LabDetail;
  }, [baseUrl]);

  const updateDrawing = useCallback((drawing: DrawingLine, patch: Partial<DrawingLine>) => {
    if (!changed(drawing, patch)) return;
    updateRef.current({ ...drawing, ...patch });
  }, []);

  const syncDrawings = useCallback(async () => {
    if (busyRef.current || import.meta.env.VITE_OCD !== "1") return;
    const id = accountRef.current;
    if (!id) return;
    busyRef.current = true;
    try {
      const detail = await loadDetail();
      if (!detail) return;
      const tradesCache: Array<JournalTrade> | null = null;
      let trades: Array<JournalTrade> | null = tradesCache;
      for (const drawing of drawingsRef.current) {
        if (
          drawing.type !== "position" ||
          drawing.tradeAccountId !== id ||
          !drawing.tradeState ||
          drawing.tradeState === "drawn"
        ) {
          continue;
        }
        const chartSymbol = symbolRef.current;
        if (drawing.tradeState === "armed" && drawing.tradeOrderId) {
          const order = (detail.orders ?? []).find((row) => row.id === drawing.tradeOrderId);
          if (!order) continue;
          if (order.status === "working" || order.status === "new") continue;
          if (order.status === "filled") {
            const wantSell = drawing.side === "short";
            const position = detail.positions.find(
              (row) =>
                row.symbol === chartSymbol &&
                (wantSell ? row.side === "sell" : row.side === "buy"),
            );
            updateDrawing(drawing, {
              tradeState: "filled",
              ...(position ? { tradePositionId: position.id } : {}),
              lots: order.lots,
              tradeError: undefined,
            });
          } else if (order.status === "cancelled" || order.status === "rejected") {
            updateDrawing(drawing, {
              tradeState: "drawn",
              tradeOrderId: undefined,
              tradeError: `order ${order.status}`,
            });
          }
          continue;
        }
        if (drawing.tradeState === "filled" && drawing.tradePositionId) {
          const position = detail.positions.find((row) => row.id === drawing.tradePositionId);
          if (position) continue;
          if (!trades) {
            trades = await journalApi
              .list({ accounts: id, limit: 50 }, baseUrl || undefined)
              .then((answer) => answer.trades)
              .catch(() => [] as JournalTrade[]);
          }
          const wantSell = drawing.side === "short";
          const closed = trades.find((trade) => {
            if (
              trade.symbol !== chartSymbol ||
              trade.status !== "closed" ||
              (wantSell ? trade.side !== "sell" : trade.side !== "buy")
            ) {
              return false;
            }
            if (drawing.stopPrice != null && trade.initialStop != null) {
              return Math.abs(trade.initialStop - drawing.stopPrice) < 1e-9;
            }
            return true;
          });
          updateDrawing(drawing, {
            tradeState: "closed",
            ...(closed
              ? {
                  tradeResultR: closed.rMultiple ?? undefined,
                  exitPrice: closed.exitAvg ?? undefined,
                }
              : {}),
          });
        }
      }
    } finally {
      busyRef.current = false;
    }
  }, [baseUrl, loadDetail, updateDrawing]);

  const applyAction = useCallback(
    async (detail: LabPositionActionDetail) => {
      const id = accountRef.current;
      if (!id || import.meta.env.VITE_OCD !== "1") return;
      const drawing = drawingsRef.current.find((row) => row.id === detail.drawingId);
      const price = marketPriceRef.current;
      if (!drawing || drawing.type !== "position") return;
      if (price == null || !(price > 0)) {
        updateDrawing(drawing, { tradeError: "the chart has no price yet" });
        return;
      }
      const lab = await loadDetail();
      if (!lab) return;
      const info = symbolInfoRef.current;
      if (!info) {
        updateDrawing(drawing, { tradeError: "the symbol has no spec" });
        return;
      }
      const sized = sizeLabPositionTool({
        drawing,
        mode: detail.mode,
        marketPrice: price,
        balance: lab.balance,
        equity: lab.equity,
        accountCurrency: (lab.account as { currency?: string }).currency ?? "USD",
        spec: {
          tickSize: info.tickSize,
          tickValue: info.tickValue,
          lotStep: 0.01,
          minLot: 0.01,
          maxLot: 100,
        },
      });
      if (!sized.ok) {
        updateDrawing(drawing, { tradeError: sized.error });
        return;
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
        const response = await fetch(`${baseUrl.replace(/\/+$/, "")}/api/trading/orders`, {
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
        updateDrawing(drawing, {
          tradeState: filled ? "filled" : "armed",
          ...(orderId ? { tradeOrderId: orderId } : {}),
          tradeAccountId: id,
          tradeError: undefined,
          lots: sized.lots,
          riskMoney: sized.riskAmount,
          rewardMoney: sized.rr != null ? sized.riskAmount * sized.rr : undefined,
          tradePlacedAt: Math.floor(Date.now() / 1000),
        });
        sentRef.current[drawing.id] = JSON.stringify({
          stop: sized.order.stop,
          ...(sized.order.take != null ? { take: sized.order.take } : {}),
          ...(!filled ? { price: sized.order.entry } : {}),
        });
        window.dispatchEvent(new Event(LAB_POSITION_REFRESH_EVENT));
        if (filled) {
          await syncDrawings();
        }
      } catch (problem) {
        updateDrawing(drawing, {
          tradeError: problem instanceof Error ? problem.message : "the order was refused",
        });
      }
    },
    [baseUrl, loadDetail, syncDrawings, updateDrawing],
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

  // Dragged lines: armed modifies the working order; filled modifies the
  // position's protective levels only.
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
      if (!target) continue;
      const payload: Record<string, number> = {
        stop: drawing.stopPrice as number,
        ...(drawing.targetPrice != null ? { take: drawing.targetPrice } : {}),
        ...(drawing.tradeState === "armed" ? { price: drawing.price } : {}),
      };
      if (payload.stop == null || !Number.isFinite(payload.stop)) continue;
      const signature = JSON.stringify(payload);
      const previous = sentRef.current[drawing.id];
      if (previous === undefined) {
        sentRef.current[drawing.id] = signature;
        continue;
      }
      if (previous === signature) continue;
      sentRef.current[drawing.id] = signature;
      void fetch(
        `${baseUrl.replace(/\/+$/, "")}/api/trading/orders/${encodeURIComponent(target)}`,
        {
          method: "PATCH",
          credentials: "include",
          headers: {
            "content-type": "application/json",
            "x-ocd-account": drawing.tradeAccountId,
          },
          body: JSON.stringify(payload),
        },
      ).catch(() => null);
    }
  }, [drawings, baseUrl]);

  return null;
}

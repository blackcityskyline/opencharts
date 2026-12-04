import { create } from "zustand";
import { uid } from "../../lib/uid.ts";
import type { Order, PlaceOrderInput, Position } from "../../services/schemas.ts";

/**
 * Paper trading inside a replay session.
 *
 * The live demo engine fills at the newest quote and writes to the shared
 * account; neither is true inside replay, where the market price is the last
 * revealed candle and everything must vanish when the session ends. This store
 * is that sandbox: in-memory only, reset on each replay start, filled at the
 * cursor price.
 */

const STARTING_BALANCE = 10_000;
/** Equity samples kept for the sparkline; older points fall off. */
const MAX_EQUITY_POINTS = 600;

export interface PaperTrade {
  id: string;
  accountId: string;
  symbolName: string;
  side: "LONG" | "SHORT";
  quantity: number;
  entryPrice: number;
  entryTime: number;
  takeProfit: number | null;
  stopLoss: number | null;
  exitPrice: number | null;
  exitTime: number | null;
  realizedPnl: number | null;
}

interface PaperState {
  lastPrices: Record<string, number>;
  trades: PaperTrade[];
  equity: Array<{ t: number; value: number }>;
  reset: () => void;
  place: (
    input: PlaceOrderInput,
    price: number,
    timeMs: number,
  ) => { ok: true; order: Order } | { ok: false; error: string };
  /** Close all of a trade or `quantity` of it, at the last marked price. */
  close: (id: string, quantity: number | null, timeMs: number) => void;
  closeAll: (timeMs: number) => void;
  setLevels: (
    id: string,
    levels: { takeProfit?: number | null; stopLoss?: number | null },
  ) => void;
  mark: (symbol: string, price: number, timeMs: number) => void;
}

const unrealized = (trade: PaperTrade, price: number): number => {
  const direction = trade.side === "LONG" ? 1 : -1;
  return (price - trade.entryPrice) * trade.quantity * direction;
};

const realizedTotal = (trades: PaperTrade[]): number =>
  trades.reduce((sum, trade) => sum + (trade.realizedPnl ?? 0), 0);

function equityValue(state: PaperState): number {
  const open = state.trades.reduce((sum, trade) => {
    const price = state.lastPrices[trade.symbolName] ?? trade.entryPrice;
    return sum + (trade.exitPrice == null ? unrealized(trade, price) : 0);
  }, 0);
  return STARTING_BALANCE + realizedTotal(state.trades) + open;
}

/** Append one sample, replacing the last when the cursor has not moved. */
function sampleEquity(state: PaperState, timeMs: number): Array<{ t: number; value: number }> {
  const value = equityValue(state);
  const last = state.equity[state.equity.length - 1];
  const next =
    last && Math.abs(last.t - timeMs) < 1
      ? [...state.equity.slice(0, -1), { t: timeMs, value }]
      : [...state.equity, { t: timeMs, value }];
  return next.slice(-MAX_EQUITY_POINTS);
}

/** Fill a trade at `price`; TP/SL levels are checked on every mark. */
function closeAt(trade: PaperTrade, price: number, timeMs: number): void {
  const direction = trade.side === "LONG" ? 1 : -1;
  trade.exitPrice = price;
  trade.exitTime = timeMs;
  trade.realizedPnl = (trade.realizedPnl ?? 0) + (price - trade.entryPrice) * trade.quantity * direction;
}

/**
 * Close `quantity` of a trade at `price`, leaving the rest open.
 *
 * A partial close keeps the entry (and therefore the trade row) and banks the
 * realized slice; a full close also stamps the exit for the orders table.
 */
function realize(
  trade: PaperTrade,
  quantity: number,
  price: number,
  timeMs: number,
): PaperTrade {
  const direction = trade.side === "LONG" ? 1 : -1;
  const qty = Math.min(quantity, trade.quantity);
  if (!(qty > 0)) return trade;
  const realizedPnl = (trade.realizedPnl ?? 0) + (price - trade.entryPrice) * qty * direction;
  const remaining = trade.quantity - qty;
  if (remaining <= 1e-9) {
    return { ...trade, exitPrice: price, exitTime: timeMs, realizedPnl };
  }
  return { ...trade, quantity: remaining, realizedPnl };
}

export const useReplayPaperStore = create<PaperState>((set) => ({
  lastPrices: {},
  trades: [],
  equity: [],

  reset: () => set({ lastPrices: {}, trades: [], equity: [] }),

  place: (input, price, timeMs) => {
    if (input.type !== "MARKET") {
      return { ok: false, error: "Replay paper trading fills market orders only" };
    }
    if (!(input.quantity > 0) || !(price > 0)) {
      return { ok: false, error: "Invalid quantity or price" };
    }
    const trade: PaperTrade = {
      id: uid(),
      accountId: input.accountId,
      symbolName: input.symbol,
      side: input.side === "BUY" ? "LONG" : "SHORT",
      quantity: input.quantity,
      entryPrice: price,
      entryTime: timeMs,
      takeProfit: input.takeProfit ?? null,
      stopLoss: input.stopLoss ?? null,
      exitPrice: null,
      exitTime: null,
      realizedPnl: null,
    };
    set((state) => {
      const trades = [...state.trades, trade];
      return {
        trades,
        lastPrices: { ...state.lastPrices, [trade.symbolName]: price },
        equity: sampleEquity({ ...state, trades }, timeMs),
      };
    });
    return { ok: true, order: orderFor(trade) };
  },

  close: (id, quantity, timeMs) =>
    set((state) => {
      const trades = state.trades.map((trade) => {
        if (trade.id !== id || trade.exitPrice != null) return trade;
        const price = state.lastPrices[trade.symbolName] ?? trade.entryPrice;
        return realize(trade, quantity ?? trade.quantity, price, timeMs);
      });
      return { trades, equity: sampleEquity({ ...state, trades }, timeMs) };
    }),

  closeAll: (timeMs) =>
    set((state) => {
      const trades = state.trades.map((trade) => {
        if (trade.exitPrice != null) return trade;
        const price = state.lastPrices[trade.symbolName] ?? trade.entryPrice;
        return realize(trade, trade.quantity, price, timeMs);
      });
      return { trades, equity: sampleEquity({ ...state, trades }, timeMs) };
    }),

  setLevels: (id, levels) =>
    set((state) => ({
      trades: state.trades.map((trade) =>
        trade.id === id
          ? {
              ...trade,
              takeProfit:
                levels.takeProfit !== undefined ? levels.takeProfit : trade.takeProfit,
              stopLoss: levels.stopLoss !== undefined ? levels.stopLoss : trade.stopLoss,
            }
          : trade,
      ),
    })),

  mark: (symbol, price, timeMs) =>
    set((state) => {
      const prices = { ...state.lastPrices, [symbol]: price };
      const trades = state.trades.map((trade) => {
        if (trade.exitPrice != null || trade.symbolName !== symbol) return trade;
        const hitTp =
          trade.takeProfit != null &&
          (trade.side === "LONG" ? price >= trade.takeProfit : price <= trade.takeProfit);
        const hitSl =
          trade.stopLoss != null &&
          (trade.side === "LONG" ? price <= trade.stopLoss : price >= trade.stopLoss);
        if (!hitTp && !hitSl) return trade;
        const closed = { ...trade };
        closeAt(closed, hitTp ? (trade.takeProfit as number) : (trade.stopLoss as number), timeMs);
        return closed;
      });
      const next = { ...state, lastPrices: prices, trades };
      return { lastPrices: prices, trades, equity: sampleEquity(next, timeMs) };
    }),
}));

/** Order row for the existing orders panel; paper fills are instant. */
function orderFor(trade: PaperTrade): Order {
  const at = new Date(trade.entryTime).toISOString();
  return {
    id: trade.id,
    accountId: trade.accountId,
    symbolName: trade.symbolName,
    side: trade.side === "LONG" ? "BUY" : "SELL",
    type: "MARKET",
    quantity: trade.quantity,
    price: null,
    stopPrice: null,
    takeProfit: trade.takeProfit,
    stopLoss: trade.stopLoss,
    status: trade.exitPrice == null ? "FILLED" : "CLOSED",
    filledQuantity: trade.quantity,
    avgFillPrice: trade.entryPrice,
    comment: "Replay paper",
    createdAt: at,
    updatedAt: at,
  };
}

/** Position row for the existing positions panel. */
export function paperPosition(trade: PaperTrade, accountId: string): Position {
  const price =
    useReplayPaperStore.getState().lastPrices[trade.symbolName] ?? trade.entryPrice;
  return {
    id: trade.id,
    accountId,
    symbolName: trade.symbolName,
    side: trade.side,
    quantity: trade.quantity,
    entryPrice: trade.entryPrice,
    currentPrice: price,
    unrealizedPnl: unrealized(trade, price),
    margin: 0,
    openedAt: new Date(trade.entryTime).toISOString(),
    takeProfit: trade.takeProfit,
    stopLoss: trade.stopLoss,
  };
}

export function paperOrders(trades: PaperTrade[]): Order[] {
  return trades.map(orderFor);
}

export const REPLAY_STARTING_BALANCE = STARTING_BALANCE;

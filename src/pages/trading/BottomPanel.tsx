import { useState, useEffect, useRef, lazy, Suspense, useSyncExternalStore } from "react";
import { BookOpen, Clock, FlaskConical, Globe, History, Newspaper, TrendingUp, Wallet } from "lucide-react";
import { useAuthStore } from "../../services/store.tsx";
import { useTradingStore } from "../../services/store.tsx";
import {
  useCancelOrder,
  useClosePosition,
  useCloseAllPositions,
  useClosedPositions,
} from "../../services/queries.ts";
import type {
  JournalEntry,
  CreateJournalEntryInput,
  UpdateJournalEntryInput,
} from "../../services/api/journal.ts";
import type { Account, ClosedPosition, Order, Position } from "../../services/schemas.ts";
import { Button } from "../../components/ui/button.tsx";
import { PanelSkeleton } from "../../components/ui/panel-skeleton.tsx";
import { toast } from "../../services/toast.ts";
import { formatCurrency, formatNumber, formatDate, cn, pnlClass } from "../../lib/utils.ts";
import { MOCK_NEWS } from "./constants.ts";
import { PositionsTable } from "./PositionsTable.tsx";
import { OrdersTable } from "./OrdersTable.tsx";
import { computeLivePnl, computeLivePrice } from "../../lib/livePnl.ts";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { useReplayPaperStore } from "./replay-paper.ts";
import { ScrollHint } from "../../components/ScrollHint.tsx";
import { tradingStore } from "../../lib/trading-store.ts";
import {
  cancelOrder as cancelBrokerOrder,
  closePosition as closeBrokerPosition,
} from "../../lib/position-actions.ts";
import { journalApi, type JournalTrade } from "../../ocd/journal.ts";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";

type TradingActionError = {
  error?: { message?: string };
  message?: string;
};

/** Closed positions from adapters that report the platform fee separately (Hyperliquid). */
type ClosedWithPlatformFee = ClosedPosition & { platformFee?: number };

// The journal, its drawer and the calendar are not part of the first chart
// (docs/ROADMAP.md → 47.1): each one is its own chunk, fetched when its tab opens.
const OcdJournalPanel = lazy(() =>
  import("./OcdJournalPanel.tsx").then((module) => ({ default: module.OcdJournalPanel })),
);
const LabPanel = lazy(() =>
  import("./LabPanel.tsx").then((module) => ({ default: module.LabPanel })),
);
const CalendarPanel = lazy(() =>
  import("./CalendarPanel.tsx").then((module) => ({ default: module.CalendarPanel })),
);
const TradeJournalPanel = lazy(() =>
  import("../../components/trading-dialogs/TradeJournalPanel.tsx").then((module) => ({
    default: module.TradeJournalPanel,
  })),
);
const AccountsPanel = lazy(() =>
  import("./AccountsPanel.tsx").then((module) => ({ default: module.AccountsPanel })),
);

type AccountOption = Pick<Account, "id"> & { label?: string | null };

function getErrorMessage(error: unknown): string {
  const actionError = error as TradingActionError;
  return actionError.error?.message || actionError.message || "Request failed";
}

export interface BottomPanelProps {
  /** The active symbol, for the calendar's default currency filter. */
  symbol: string;
  tab:
    | "positions"
    | "orders"
    | "history"
    | "accounts"
    | "journal"
    | "lab"
    | "calendar"
    | "news"
    | "transactions";
  onTabChange: (
    t:
      | "positions"
      | "orders"
      | "history"
      | "accounts"
      | "journal"
      | "lab"
      | "calendar"
      | "news"
      | "transactions",
  ) => void;
  positions: Position[];
  orders: Order[];
  accountId: string | null;
  onModifyPosition?: (position: Position) => void;
  onModifyOrder?: (order: Order) => void;
  onSelectPositionSymbol?: (symbolName: string) => void;
  onSelectOrderSymbol?: (symbolName: string) => void;
  journalEntries: JournalEntry[];
  journalLoading: boolean;
  onCreateJournal: (data: CreateJournalEntryInput) => void;
  onUpdateJournal: (id: string, data: UpdateJournalEntryInput) => void;
  onDeleteJournal: (id: string) => void;
  height?: number;
  isFeedConnected?: boolean;
}

export function BottomPanel({
  symbol,
  tab,
  onTabChange,
  positions,
  orders,
  accountId,
  onModifyPosition,
  onModifyOrder,
  onSelectPositionSymbol,
  onSelectOrderSymbol,
  journalEntries,
  journalLoading,
  onCreateJournal,
  onUpdateJournal,
  onDeleteJournal,
  height = 220,
  isFeedConnected = true,
}: BottomPanelProps) {
  const isDemo = useAuthStore((s) => s.isDemo);
  const isOcd = import.meta.env.VITE_OCD === "1";
  const isReplaying = useTradingStore((s) => s.isReplaying);
  const broker = useSyncExternalStore(
    tradingStore.subscribe,
    tradingStore.getState,
    tradingStore.getState,
  );
  const cancelOrder = useCancelOrder();
  const closePosition = useClosePosition();
  const closeAllPositions = useCloseAllPositions();
  const accounts = useTradingStore((s) => s.accounts as AccountOption[]);
  const brokerSelectedId = broker.selected[0] ?? null;
  const brokerAccount = brokerSelectedId
    ? broker.accounts.find((account) => account.id === brokerSelectedId)
    : undefined;
  const brokerNoAccount = isOcd && (broker.accounts.length === 0 || !brokerSelectedId);
  let brokerBlockReason: string | null = null;
  if (isOcd && !brokerNoAccount) {
    if (brokerAccount?.tradingEnabled === false) {
      brokerBlockReason =
        brokerAccount.statusReason || `Trading is off for ${brokerAccount.label || brokerSelectedId}`;
    } else if (brokerAccount?.status && brokerAccount.status !== "connected") {
      brokerBlockReason = brokerAccount.statusReason || `Account is ${brokerAccount.status}`;
    } else if (brokerSelectedId) {
      const error = broker.accountErrors?.[brokerSelectedId];
      if (error) brokerBlockReason = error;
    }
  }
  const activeAccount = isOcd
    ? brokerAccount
      ? { id: brokerAccount.id, label: brokerAccount.label }
      : undefined
    : accounts.find((account) => account.id === accountId);
  const effectiveAccountId = isOcd ? brokerSelectedId : accountId;

  // Replay trades live in the paper sandbox: close at the cursor price, never
  // through the broker mutations, and they disappear with the session.
  const paperClose = (positionId: string, quantity: number | null) => {
    const timeMs = useTradingStore.getState().replayCursorTimestamp ?? Date.now();
    useReplayPaperStore.getState().close(positionId, quantity, timeMs);
  };

  const handleCancel = (orderId: string) => {
    if (isOcd) {
      const target = brokerSelectedId ?? accountId;
      if (!target) return;
      if (!isFeedConnected) {
        toast.warning("No Data Feed", "Cannot cancel orders while disconnected");
        return;
      }
      void cancelBrokerOrder(target, orderId)
        .then(() => {
          toast.info("Order Cancelled", "Pending order has been cancelled");
          return tradingStore.resync();
        })
        .catch((err: unknown) => toast.error("Cancel Failed", getErrorMessage(err)));
      return;
    }
    if (isReplaying) {
      toast.info("Replay Orders Fill Instantly", "There is no pending order to cancel");
      return;
    }
    if (!accountId || isDemo) {
      if (isDemo) toast.warning("Demo Mode", "Trading actions are disabled in demo mode");
      return;
    }
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot cancel orders while disconnected");
      return;
    }
    if (cancelOrder.isPending) return;
    cancelOrder.mutate(
      { orderId, accountId },
      {
        onSuccess: () => toast.info("Order Cancelled", "Pending order has been cancelled"),
        onError: (err: unknown) => toast.error("Cancel Failed", getErrorMessage(err)),
      },
    );
  };

  const handleClosePosition = (positionId: string) => {
    if (isOcd) {
      const target =
        positions.find((row) => row.id === positionId)?.accountId ??
        brokerSelectedId ??
        accountId;
      if (!target) return;
      if (!isFeedConnected) {
        toast.warning("No Data Feed", "Cannot close positions while disconnected");
        return;
      }
      void closeBrokerPosition(target, positionId, null)
        .then(() => {
          toast.success("Position Closed", "Position has been closed");
          return tradingStore.resync();
        })
        .catch((err: unknown) => toast.error("Close Failed", getErrorMessage(err)));
      return;
    }
    if (isReplaying) {
      paperClose(positionId, null);
      toast.success("Paper Position Closed", "Paper position has been closed");
      return;
    }
    if (!accountId || isDemo) {
      if (isDemo) toast.warning("Demo Mode", "Trading actions are disabled in demo mode");
      return;
    }
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot close positions while disconnected");
      return;
    }
    if (closePosition.isPending) return;
    closePosition.mutate(
      { positionId, accountId },
      {
        onSuccess: () => toast.success("Position Closed", "Position has been closed"),
        onError: (err: unknown) => toast.error("Close Failed", getErrorMessage(err)),
      },
    );
  };

  const handlePartialClose = (positionId: string, quantity: number) => {
    if (isOcd) {
      const target =
        positions.find((row) => row.id === positionId)?.accountId ??
        brokerSelectedId ??
        accountId;
      if (!target) return;
      if (!isFeedConnected) {
        toast.warning("No Data Feed", "Cannot close positions while disconnected");
        return;
      }
      void closeBrokerPosition(target, positionId, quantity)
        .then(() => {
          toast.success("Partial Close", `Closed ${quantity} of the position`);
          return tradingStore.resync();
        })
        .catch((err: unknown) => toast.error("Partial Close Failed", getErrorMessage(err)));
      return;
    }
    if (isReplaying) {
      paperClose(positionId, quantity);
      toast.success("Paper Partial Close", `Closed ${quantity} of the position`);
      return;
    }
    if (!accountId || isDemo) {
      if (isDemo) toast.warning("Demo Mode", "Trading actions are disabled in demo mode");
      return;
    }
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot close positions while disconnected");
      return;
    }
    if (closePosition.isPending) return;
    closePosition.mutate(
      { positionId, accountId, quantity },
      {
        onSuccess: () => toast.success("Partial Close", `Closed ${quantity} of the position`),
        onError: (err: unknown) => toast.error("Partial Close Failed", getErrorMessage(err)),
      },
    );
  };

  const handleCloseAll = () => {
    if (isOcd) {
      const state = tradingStore.getState();
      const ids = state.selected;
      if (ids.length === 0) return;
      if (!isFeedConnected) {
        toast.warning("No Data Feed", "Cannot close positions while disconnected");
        return;
      }
      const jobs = ids.flatMap((id) =>
        (state.positions[id] ?? []).map((row) => closeBrokerPosition(id, row.id, null)),
      );
      void Promise.all(jobs)
        .then(() => {
          toast.success("All Closed", "All positions have been closed");
          return tradingStore.resync();
        })
        .catch((err: unknown) => toast.error("Close All Failed", getErrorMessage(err)));
      return;
    }
    if (isReplaying) {
      const timeMs = useTradingStore.getState().replayCursorTimestamp ?? Date.now();
      useReplayPaperStore.getState().closeAll(timeMs);
      toast.success("Paper Positions Closed", "All paper positions have been closed");
      return;
    }
    if (!accountId || isDemo) {
      if (isDemo) toast.warning("Demo Mode", "Trading actions are disabled in demo mode");
      return;
    }
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot close positions while disconnected");
      return;
    }
    closeAllPositions.mutate(accountId, {
      onSuccess: () => toast.success("All Closed", "All positions have been closed"),
      onError: (err: unknown) => toast.error("Close All Failed", getErrorMessage(err)),
    });
  };

  const brokerViewPositions: Position[] = (() => {
    if (!isOcd) return [];
    const rows: Position[] = [];
    for (const id of broker.selected) {
      for (const row of broker.positions[id] ?? []) {
        rows.push({
          id: row.id,
          accountId: id,
          symbolName: row.symbol,
          side: row.side.toLowerCase() === "sell" ? "SHORT" : "LONG",
          quantity: row.lots,
          entryPrice: row.entry,
          unrealizedPnl: 0,
          margin: 0,
          openedAt: new Date(
            row.openedAt < 1_000_000_000_000 ? row.openedAt * 1000 : row.openedAt,
          ).toISOString(),
          takeProfit: row.take,
          stopLoss: row.stop,
        });
      }
    }
    return rows;
  })();
  const brokerViewOrders: Order[] = (() => {
    if (!isOcd) return [];
    const rows: Order[] = [];
    for (const id of broker.selected) {
      for (const row of broker.orders[id] ?? []) {
        rows.push({
          id: row.id,
          accountId: id,
          symbolName: row.symbol,
          side: row.side.toUpperCase() === "SELL" ? "SELL" : "BUY",
          type:
            row.kind.toUpperCase() === "LIMIT"
              ? "LIMIT"
              : row.kind.toUpperCase() === "STOP"
                ? "STOP"
                : "MARKET",
          quantity: row.lots,
          price: row.price,
          stopPrice: null,
          takeProfit: row.take,
          stopLoss: row.stop,
          status: row.status.toUpperCase() === "WORKING" ? "PENDING" : row.status.toUpperCase(),
          filledQuantity: 0,
          avgFillPrice: null,
          comment: null,
          createdAt: new Date(0).toISOString(),
          updatedAt: new Date(0).toISOString(),
        });
      }
    }
    return rows;
  })();
  const viewPositions = isOcd ? brokerViewPositions : positions;
  const viewOrders = isOcd ? brokerViewOrders : orders;
  const ticks = useTradingStore((s) => s.ticks);
  const openPositions = viewPositions
    .filter((position) => position.quantity > 0)
    .map((p) => {
      const tick = ticks[p.symbolName];
      if (!tick) return p;
      return {
        ...p,
        currentPrice: computeLivePrice(p, tick),
        unrealizedPnl: computeLivePnl(p, tick),
      };
    });
  const pendingOrders = viewOrders.filter(
    (order) => order.status === "PENDING" || order.status === "NEW",
  );
  const totalPnl = openPositions.reduce((sum, position) => sum + (position.unrealizedPnl || 0), 0);

  const tabs: {
    key: typeof tab;
    label: string;
    icon: typeof Clock;
    count?: number;
  }[] = [
    {
      key: "positions",
      label: "Positions",
      icon: TrendingUp,
      count: openPositions.length,
    },
    {
      key: "orders",
      label: "Orders",
      icon: Clock,
      count: pendingOrders.length,
    },
    { key: "history", label: "Trade History", icon: History },
    { key: "accounts", label: "Accounts", icon: Wallet },
    { key: "transactions", label: "Transactions", icon: Wallet },
    {
      key: "journal",
      label: "Journal",
      icon: BookOpen,
      count: journalEntries.length,
    },
    { key: "lab", label: "Lab", icon: FlaskConical },
    { key: "calendar", label: "Calendar", icon: Globe },
    { key: "news", label: "News", icon: Newspaper },
  ];
  // The calendar and news tabs are sample data; a live broker must not show it.
  const hyperliquid = isHyperliquidMode();
  const visibleTabs = tabs.filter((t) => {
    if (hyperliquid && (t.key === "calendar" || t.key === "news")) return false;
    if ((t.key === "lab" || t.key === "accounts" || t.key === "transactions") && !isOcd)
      return false;
    return true;
  });

  return (
    <div
      data-testid="bottom-panel"
      className="border-t border-border/40 flex flex-col shrink-0 bg-card max-h-[150px] md:max-h-none"
      // The header never shrinks away: dragging past it folds only the body.
      style={{ height, minHeight: 28 }}
    >
      {/* Tab bar — tabs scroll, the tool row stays put on the right */}
      <div className="flex h-7 items-center border-b border-border bg-card text-xs shrink-0">
        <ScrollHint
          wrapperClassName="flex-1 min-w-0"
          className="flex h-full items-center gap-0.5 px-2"
        >
        {visibleTabs.map((t) => (
          <button
            key={t.key}
            onClick={() => onTabChange(t.key)}
            className={cn(
              "flex items-center gap-1 px-2.5 py-1 rounded shrink-0 whitespace-nowrap",
              tab === t.key
                ? "bg-card text-foreground shadow-sm"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <t.icon className="h-3 w-3" />
            <span className="hidden md:inline">{t.label}</span>
            {t.count !== undefined && t.count > 0 && (
              <span className="bg-primary text-primary-foreground rounded-full px-1.5 text-[9px]">
                {t.count}
              </span>
            )}
          </button>
        ))}

        {tab === "positions" && openPositions.length > 0 && (
          <div className="ml-auto flex items-center gap-2">
            <span className={cn("font-mono text-xs font-semibold", pnlClass(totalPnl))}>
              P&L: {totalPnl >= 0 ? "+" : ""}
              {formatCurrency(totalPnl)}
            </span>
            <Button
              variant="destructive"
              size="sm"
              onClick={handleCloseAll}
              className="text-[10px] h-5"
              disabled={
                !isReplaying &&
                (closeAllPositions.isPending || isDemo || !isFeedConnected)
              }
            >
              Close All
            </Button>
          </div>
        )}

        {activeAccount &&
          (tab === "positions" ||
            tab === "orders" ||
            tab === "history" ||
            tab === "transactions") && (
            <span className="ml-auto text-[10px] text-muted-foreground font-mono px-2">
              {activeAccount.label || effectiveAccountId?.slice(0, 8)}
            </span>
          )}
        </ScrollHint>
      </div>

      {/* Content */}
      <div className="flex-1 min-h-0 overflow-auto">
        {isOcd &&
        (tab === "positions" ||
          tab === "orders" ||
          tab === "history" ||
          tab === "transactions") &&
        (brokerNoAccount || brokerBlockReason) ? (
          <div className="flex h-full items-center justify-center gap-2 p-2 text-xs text-muted-foreground">
            {brokerNoAccount ? (
              <>
                <span>no trading account</span>
                <button
                  type="button"
                  className="rounded border border-border px-2 py-0.5 text-foreground hover:border-primary"
                  onClick={() =>
                    window.dispatchEvent(
                      new CustomEvent(OPEN_CHART_SETTINGS, {
                        detail: "accounts",
                        cancelable: true,
                      }),
                    )
                  }
                >
                  Trading accounts
                </button>
              </>
            ) : (
              <span role="status">{brokerBlockReason}</span>
            )}
          </div>
        ) : (
          <>
        {tab === "positions" && (
          <PositionsTable
            positions={openPositions}
            onClose={handleClosePosition}
            onModify={onModifyPosition as unknown as ((p: { id: string }) => void) | undefined}
            onPartialClose={handlePartialClose}
            onSelectSymbol={onSelectPositionSymbol}
          />
        )}
        {tab === "orders" && (
          <OrdersTable
            orders={pendingOrders}
            onCancel={handleCancel}
            onModify={onModifyOrder as unknown as ((order: { id: string }) => void) | undefined}
            onSelectSymbol={onSelectOrderSymbol}
          />
        )}
        {tab === "history" &&
          (isOcd ? (
            <OcdTradeHistory accountIds={broker.selected} />
          ) : (
            <TradeHistoryTable accountId={accountId} />
          ))}
        {tab === "transactions" && isOcd && <OcdTransactions accountIds={broker.selected} />}
        {tab === "accounts" && import.meta.env.VITE_OCD === "1" && (
          <Suspense fallback={<PanelSkeleton />}>
            <AccountsPanel />
          </Suspense>
        )}
        {tab === "journal" && import.meta.env.VITE_OCD === "1" && (
          <Suspense fallback={<PanelSkeleton />}>
            <OcdJournalPanel />
          </Suspense>
        )}
        {tab === "journal" && import.meta.env.VITE_OCD !== "1" && (
          <Suspense fallback={<PanelSkeleton />}>
            <TradeJournalPanel
              entries={journalEntries}
              isLoading={journalLoading}
              accountId={accountId}
              onCreateEntry={
                onCreateJournal as unknown as (
                  data: Partial<{ notes: string; tags: string[] }> & {
                    notes: string;
                    tags: string[];
                  },
                ) => void
              }
              onUpdateEntry={
                onUpdateJournal as unknown as (
                  id: string,
                  data: Partial<{ notes: string; tags: string[] }> & {
                    notes: string;
                    tags: string[];
                  },
                ) => void
              }
              onDeleteEntry={onDeleteJournal}
            />
          </Suspense>
        )}
        {tab === "lab" && import.meta.env.VITE_OCD === "1" && (
          <Suspense fallback={<PanelSkeleton />}>
            <LabPanel />
          </Suspense>
        )}
        {tab === "calendar" && (
          <Suspense fallback={<PanelSkeleton />}>
            <CalendarPanel symbol={symbol} />
          </Suspense>
        )}
        {tab === "news" && <NewsFeed />}
          </>
        )}
      </div>
    </div>
  );
}

// ── 77.1 Server-backed history and transactions ─────────────
function OcdTradeHistory({ accountIds }: { accountIds: string[] }) {
  const [trades, setTrades] = useState<JournalTrade[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const key = accountIds.join(",");
  const lastSync = useSyncExternalStore(
    tradingStore.subscribe,
    () => tradingStore.getState().lastSync,
    () => tradingStore.getState().lastSync,
  );
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      void journalApi
        .list({ accounts: key, limit: 100 })
        .then((result) => {
          if (cancelled) return;
          setTrades(result.trades);
          setError(null);
        })
        .catch((problem: unknown) => {
          if (cancelled) return;
          setError(problem instanceof Error ? problem.message : "history unavailable");
          setTrades([]);
        });
    };
    load();
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") load();
    }, 2_500);
    const onVisible = () => {
      if (document.visibilityState === "visible") load();
    };
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onVisible);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
    };
  }, [key, lastSync]);

  if (error) return <p role="alert" className="p-2 text-xs text-destructive">{error}</p>;
  if (trades === null)
    return <p className="p-2 text-xs text-muted-foreground">Loading...</p>;
  if (trades.length === 0)
    return <p className="p-2 text-xs text-muted-foreground">No trade history yet</p>;
  return (
    <table className="w-full text-[11px]">
      <thead className="sticky top-0 bg-card z-10">
        <tr>
          <th>Closed</th>
          <th>Symbol</th>
          <th>Side</th>
          <th>Lots</th>
          <th>Entry</th>
          <th>Exit</th>
          <th>Net P&amp;L</th>
        </tr>
      </thead>
      <tbody>
        {trades.map((trade) => (
          <tr key={trade.id} className="hover:bg-secondary/30">
            <td className="text-muted-foreground font-mono">
              {trade.closedAt ? formatDate(new Date(trade.closedAt * 1000).toISOString()) : "--"}
            </td>
            <td className="font-semibold">{trade.symbol}</td>
            <td className={trade.side === "buy" ? "text-buy" : "text-sell"}>{trade.side}</td>
            <td className="font-mono">{trade.lotsTotal}</td>
            <td className="font-mono">{formatNumber(trade.entryAvg, 5)}</td>
            <td className="font-mono">
              {trade.exitAvg != null ? formatNumber(trade.exitAvg, 5) : "--"}
            </td>
            <td className={cn("font-mono font-semibold", pnlClass(trade.net))}>
              {`${trade.net >= 0 ? "+" : ""}${trade.net.toFixed(2)}`}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function OcdTransactions({ accountIds }: { accountIds: string[] }) {
  const [rows, setRows] = useState<
    Array<{
      id: string;
      ts: number;
      kind: string;
      side: string;
      symbol: string;
      lots: number;
      price: number;
      gross: number;
      commission: number;
      swap: number;
    }> | null
  >(null);
  const [error, setError] = useState<string | null>(null);
  const key = accountIds.join(",");
  const lastSync = useSyncExternalStore(
    tradingStore.subscribe,
    () => tradingStore.getState().lastSync,
    () => tradingStore.getState().lastSync,
  );
  useEffect(() => {
    let cancelled = false;
    const load = () => {
      void journalApi
        .list({ accounts: key, limit: 50 })
        .then(async (result) => {
          const details = await Promise.all(
            result.trades.slice(0, 20).map((trade) =>
              journalApi
                .detail(trade.id)
                .then((detail) => ({ trade, detail }))
                .catch(() => null),
            ),
          );
          if (cancelled) return;
          const flat = details.flatMap((entry) =>
            entry
              ? entry.detail.fills.map((fill, index) => ({
                  id: `${entry.trade.id}:${index}`,
                  ts: fill.ts,
                  kind: fill.kind,
                  side: fill.side,
                  symbol: entry.trade.symbol,
                  lots: fill.lots,
                  price: fill.price,
                  gross: fill.gross,
                  commission: fill.commission,
                  swap: fill.swap,
                }))
              : [],
          );
          setRows(flat);
          setError(null);
        })
        .catch((problem: unknown) => {
          if (cancelled) return;
          setError(problem instanceof Error ? problem.message : "transactions unavailable");
          setRows([]);
        });
    };
    load();
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") load();
    }, 2_500);
    const onVisible = () => {
      if (document.visibilityState === "visible") load();
    };
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("focus", onVisible);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
    };
  }, [key, lastSync]);

  if (error) return <p role="alert" className="p-2 text-xs text-destructive">{error}</p>;
  if (rows === null)
    return <p className="p-2 text-xs text-muted-foreground">Loading...</p>;
  if (rows.length === 0)
    return <p className="p-2 text-xs text-muted-foreground">No transactions yet</p>;
  return (
    <table className="w-full text-[11px]">
      <thead className="sticky top-0 bg-card z-10">
        <tr>
          <th>Time</th>
          <th>Kind</th>
          <th>Symbol</th>
          <th>Side</th>
          <th>Lots</th>
          <th>Price</th>
          <th>Commission</th>
          <th>Swap</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((row) => (
          <tr key={row.id} className="hover:bg-secondary/30">
            <td className="text-muted-foreground font-mono">
              {formatDate(new Date(row.ts * 1000).toISOString())}
            </td>
            <td>{row.kind}</td>
            <td className="font-semibold">{row.symbol}</td>
            <td className={row.side === "buy" ? "text-buy" : "text-sell"}>{row.side}</td>
            <td className="font-mono">{row.lots}</td>
            <td className="font-mono">{formatNumber(row.price, 5)}</td>
            <td className="font-mono">{row.commission.toFixed(2)}</td>
            <td className="font-mono">{row.swap.toFixed(2)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

// ── Trade History Table ──────────────────────────────────────
function TradeHistoryTable({ accountId }: { accountId: string | null }) {
  const [page, setPage] = useState(1);
  const { data: closedData, isLoading } = useClosedPositions(accountId, page);
  const trades: ClosedWithPlatformFee[] = closedData?.data || [];
  const showPlatformFee = trades.some((t) => t.platformFee !== undefined);
  const totalPages = closedData?.totalPages || 1;
  const accounts = useTradingStore((s) => s.accounts as AccountOption[]);
  const activeAccount = accounts.find((account) => account.id === accountId);

  const prevAccRef = useRef(accountId);
  useEffect(() => {
    if (prevAccRef.current !== accountId) {
      setPage(1);
      prevAccRef.current = accountId;
    }
  }, [accountId]);

  if (!accountId)
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground text-xs">
        Select an account
      </div>
    );
  if (isLoading)
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground text-xs">
        Loading...
      </div>
    );
  if (trades.length === 0)
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground text-xs">
        No trade history yet
        {activeAccount ? ` for ${activeAccount.label || accountId?.slice(0, 8)}` : ""}
      </div>
    );

  return (
    <div className="flex flex-col h-full">
      <table className="w-full text-[11px]">
        <thead className="sticky top-0 bg-card z-10">
          <tr>
            <th>Closed</th>
            <th>Symbol</th>
            <th>Side</th>
            <th>Volume</th>
            <th>Entry</th>
            <th>Exit</th>
            <th>{showPlatformFee ? "Fees" : "Commission"}</th>
            <th>Gross P&L</th>
            <th>Net P&L</th>
          </tr>
        </thead>
        <tbody>
          {trades.map((t) => {
            const platform = t.platformFee ?? 0;
            const comm = (t.commission ?? 0) + platform;
            const gross = t.realizedPnl ?? 0;
            const net = gross - comm;
            return (
              <tr key={t.id} className="hover:bg-secondary/30">
                <td className="text-muted-foreground font-mono">
                  {formatDate(t.closedAt || t.openedAt)}
                </td>
                <td className="font-semibold">{t.symbolName}</td>
                <td className={t.side === "LONG" ? "text-buy" : "text-sell"}>{t.side}</td>
                <td className="font-mono">{t.quantity}</td>
                <td className="font-mono">{t.entryPrice ? formatNumber(t.entryPrice, 5) : "--"}</td>
                <td className="font-mono">{t.exitPrice ? formatNumber(t.exitPrice, 5) : "--"}</td>
                <td
                  className="font-mono text-muted-foreground"
                  title={
                    showPlatformFee
                      ? `Exchange fee ${(t.commission ?? 0).toFixed(4)} + platform fee ${platform.toFixed(4)} (closing fills only)`
                      : undefined
                  }
                >
                  {comm > 0 ? `-${comm.toFixed(2)}` : "0.00"}
                </td>
                <td
                  className={cn(
                    "font-mono",
                    gross >= 0 ? "text-success/70" : "text-destructive/70",
                  )}
                >
                  {`${gross >= 0 ? "+" : ""}${gross.toFixed(2)}`}
                </td>
                <td className={cn("font-mono font-semibold", pnlClass(net))}>
                  {`${net >= 0 ? "+" : ""}${net.toFixed(2)}`}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {totalPages > 1 && (
        <div className="flex items-center justify-center gap-2 py-1 border-t border-border text-[10px]">
          <button
            onClick={() => setPage(Math.max(1, page - 1))}
            disabled={page <= 1}
            className="px-1.5 py-0.5 rounded bg-secondary hover:bg-secondary/80 disabled:opacity-40"
          >
            Prev
          </button>
          <span className="text-muted-foreground">
            {page} / {totalPages}
          </span>
          <button
            onClick={() => setPage(Math.min(totalPages, page + 1))}
            disabled={page >= totalPages}
            className="px-1.5 py-0.5 rounded bg-secondary hover:bg-secondary/80 disabled:opacity-40"
          >
            Next
          </button>
        </div>
      )}
    </div>
  );
}

// ── News Feed ────────────────────────────────────────────────
function NewsFeed() {
  const impactStyle = {
    bullish: "text-buy",
    bearish: "text-sell",
    neutral: "text-muted-foreground",
  };

  return (
    <div className="divide-y divide-border/30">
      <div className="px-3 py-1.5 bg-secondary/40 text-[10px] text-muted-foreground flex items-center gap-1.5">
        <span className="font-medium uppercase tracking-wide">Sample data</span>
        <span>— OpenCharts ships no news feed; connect a provider to make this live.</span>
      </div>
      {MOCK_NEWS.map((item, i) => (
        <div key={i} className="px-3 py-2 hover:bg-secondary/30 cursor-pointer">
          <div className="flex items-center gap-2 text-[10px] text-muted-foreground mb-0.5">
            <span>{item.time}</span>
            <span className="text-muted-foreground">|</span>
            <span>{item.source}</span>
            <span className={cn("font-semibold", impactStyle[item.impact])}>
              {item.impact.toUpperCase()}
            </span>
          </div>
          <p className="text-xs leading-snug">{item.title}</p>
        </div>
      ))}
    </div>
  );
}

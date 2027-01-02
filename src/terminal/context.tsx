import { useQueryClient } from "@tanstack/react-query";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { useIsFeedConnected } from "../components/ConnectionIndicator.tsx";
import {
  TerminalContext,
  type ConfirmOrderState,
  type TerminalContextValue,
} from "./use-terminal.ts";
import { OrderConfirmDialog } from "../components/trading-dialogs/OrderConfirmDialog.tsx";
import { OrderModifyDialog } from "../components/trading-dialogs/OrderModifyDialog.tsx";
import { PositionModifyDialog } from "../components/trading-dialogs/PositionModifyDialog.tsx";
import { useChartDrawings } from "../hooks/useChartDrawings.ts";
import {
  getChartPreferencesFromStorage,
  updateChartPreferences,
  useChartPreferences,
} from "../hooks/useChartPreferences.ts";
import { useTradeSound } from "../hooks/useTradeSound.ts";
import { safeStorage } from "../lib/safe-storage.ts";
import { applyDefaultPreset } from "../lib/indicator-plugins/templates.ts";
import { userData } from "../lib/user-data.ts";
import { onKvChange } from "../ocd/sync.ts";
import type { IndicatorType } from "../lib/indicator-plugins/registry.ts";
import {
  addInstance,
  createInstance,
  duplicateInstance,
  removeInstance,
  reorderInstance,
  sanitizeInstances,
  serializeInstances,
  toggleInstance,
  updateInstance,
  updateInstancePane,
  updateInstanceParams,
  type ZOrderMove,
} from "../lib/indicator-plugins/instances.ts";
import type { IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import type { CreateJournalEntryInput, UpdateJournalEntryInput } from "../services/api/journal.ts";
import { api } from "../services/api.ts";
import {
  useCancelOrder,
  useCandles,
  useCloseAllPositions,
  useClosePosition,
  useCreateJournalEntry,
  useDeleteJournalEntry,
  useJournalEntries,
  useOrders,
  usePositions,
  useSymbols,
  useUpdateJournalEntry,
} from "../services/queries.ts";
import type { Order, PlaceOrderInput, Position, Symbol } from "../services/schemas.ts";
import { getAdapter, hasAdapter } from "../adapter/registry.ts";
import { isIntervalChartable } from "../pages/trading/interval-resample.ts";
import { useTradingStore } from "../services/store.tsx";
import { APP_MODE_EVENT } from "../hooks/useAppearance.ts";
import { toast } from "../services/toast.ts";
import { tradingStore } from "../lib/trading-store.ts";
import {
  cancelOrder as cancelBrokerOrder,
  closePosition as closeBrokerPosition,
  setProtection,
} from "../lib/position-actions.ts";
import { sendLeg, type SendIntent, type SizedLeg } from "../lib/trade-send.ts";
import { clientId } from "../lib/trade-actions.ts";
import { uid } from "../lib/uid.ts";

/** Placed indicators survive reloads; templates are the named alternative. */
const INDICATORS_KEY = "oc_indicators";
/** Set when the trader removes Volume, so a reload does not put it back. */
const VOLUME_REMOVED_KEY = "oc_volume_removed";

/** Stored indicators, with Volume added once for charts that never had it. */
function loadStoredIndicators(): IndicatorInstance[] {
  let list: IndicatorInstance[];
  try {
    list = sanitizeInstances(JSON.parse(userData.get(INDICATORS_KEY) ?? "[]"));
  } catch {
    list = [];
  }
  const volumeRemoved = userData.get(VOLUME_REMOVED_KEY) != null;
  if (!volumeRemoved && !list.some((instance) => instance.type === "VOL")) {
    const volume = createInstance("VOL");
    if (volume) list = [volume, ...list];
  }
  return list;
}
import {
  type DrawingTool,
  type MagnetMode,
  TIMEFRAMES,
  type Timeframe,
  timeframeMeta,
} from "../pages/trading/constants.ts";
import { useReplayChartData } from "../pages/trading/useReplayChartData.ts";
import { useReplayPlayback } from "../pages/trading/useReplayPlayback.ts";
import { paperOrders, paperPosition, useReplayPaperStore } from "../pages/trading/replay-paper.ts";
import { getPipDigits } from "../pages/trading/utils.ts";

/**
 * Shared terminal state.
 *
 * Everything the panels need — the charted symbol and timeframe, candles,
 * drawings, indicators, positions, orders and the actions that change them —
 * lives here rather than in one page component. That is what makes the panels
 * mountable on their own: an application can render just `<Chart />`, or a
 * chart beside its own order form, instead of taking the whole terminal.
 *
 * Layout belongs to whoever composes the panels, so no panel sizes, tab
 * selections or visibility flags are kept here.
 */

/** Stored timeframe for a symbol, or the 15m default. */
function readStoredTimeframe(symbol: string): Timeframe {
  const saved = safeStorage.getItem(`tf_${symbol}`);
  return saved && TIMEFRAMES.includes(saved as Timeframe) ? (saved as Timeframe) : "15m";
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === "object" && "message" in err) {
    const message = (err as { message?: string }).message;
    if (typeof message === "string" && message.length > 0) return message;
  }
  return "Request failed";
}

/** How many bars to request once the first paint has landed. */
function deepLimitFor(timeframe: Timeframe): number {
  switch (timeframe) {
    case "1m":
      return 3_000;
    case "5m":
      return 5_000;
    case "15m":
      return 12_000;
    case "30m":
      return 8_000;
    case "1h":
      return 8_000;
    case "4h":
      return 4_000;
    case "1d":
      return 2_000;
    case "1w":
      return 520;
    default:
      return 5_000;
  }
}

/** Paper fills are stamped with the replay cursor, not wall-clock time. */
function replayTimeMs(): number {
  return useTradingStore.getState().replayCursorTimestamp ?? Date.now();
}

export function TerminalProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  // 80.1: the chart and panels follow the account menu's Mode immediately.
  const [appLight, setAppLight] = useState(
    () => typeof document !== "undefined" && document.documentElement.classList.contains("light"),
  );
  useEffect(() => {
    const sync = () => setAppLight(document.documentElement.classList.contains("light"));
    window.addEventListener(APP_MODE_EVENT, sync);
    return () => window.removeEventListener(APP_MODE_EVENT, sync);
  }, []);
  const isOcd = import.meta.env.VITE_OCD === "1";
  const broker = useSyncExternalStore(
    tradingStore.subscribe,
    tradingStore.getState,
    tradingStore.getState,
  );

  /** Latest revealed replay candle; the paper fill price. Set below. */
  const replayCandlesRef = useRef<{ close: number }[] | null>(null);

  const {
    selectedSymbol,
    setSelectedSymbol,
    ticks,
    updateTick,
    activeAccountId,
    replayVersion,
    isReplaying,
  } = useTradingStore();
  const effectiveAccountId = isOcd ? (broker.selected[0] ?? null) : activeAccountId;
  const legacyAccountId = isOcd ? null : activeAccountId;

  // 77.1: keep the legacy account selectors in step with the broker selection
  // so chart overlays, hotkeys and dialogs act on the same account.
  useEffect(() => {
    if (!isOcd) return;
    if (tradingStore.getState().accounts.length === 0) void tradingStore.start();
    const sync = () => {
      const state = tradingStore.getState();
      const accounts = state.accounts.map((account) => {
        const balance = state.balances[account.id];
        return {
          id: account.id,
          userId: "local-user",
          templateId: account.id,
          label: account.label,
          status: account.status,
          balance: balance?.balance ?? 0,
          equity: balance?.equity ?? balance?.balance ?? 0,
          margin: balance?.marginUsed ?? 0,
          freeMargin: balance?.freeMargin ?? 0,
          phase: "active",
          startDate: new Date(0).toISOString(),
          createdAt: new Date(0).toISOString(),
          updatedAt: new Date(0).toISOString(),
          isHftMode: false,
        };
      });
      useTradingStore.setState({
        accounts: accounts as unknown as ReturnType<
          typeof useTradingStore.getState
        >["accounts"],
        activeAccountId: state.selected[0] ?? null,
      });
    };
    sync();
    return tradingStore.subscribe(sync);
  }, [isOcd]);

  // ── Timeframe, held per symbol so switching reads the stored one in render
  const [timeframeBySymbol, setTimeframeBySymbol] = useState<Partial<Record<string, Timeframe>>>(
    {},
  );
  const timeframe: Timeframe =
    timeframeBySymbol[selectedSymbol] ?? readStoredTimeframe(selectedSymbol);
  const setTimeframe = useCallback(
    (tf: Timeframe, symbol = selectedSymbol) => {
      // The picker lists every interval; a source serves a subset. Refusing
      // here covers the dropdown, the favourites row and a restored key.
      const served = hasAdapter() ? getAdapter().marketData.supportedIntervals : undefined;
      if (!isIntervalChartable(tf, served)) {
        toast.error("Interval unavailable", timeframeMeta(tf).label);
        return;
      }
      setTimeframeBySymbol((prev) => ({ ...prev, [symbol]: tf }));
      safeStorage.setItem(`tf_${symbol}`, tf);
    },
    [selectedSymbol],
  );

  // ── Chart configuration
  const chartPrefs = useChartPreferences();
  const [activeIndicators, setActiveIndicators] = useState<IndicatorInstance[]>(
    loadStoredIndicators,
  );

  /**
   * Every indicator change goes through here: the next list is derived from the
   * latest *stored* list, never from the React snapshot of the render that made
   * the click. A `kv` event (another tab, or this tab's own write echoed back)
   * can land between the two, and writing the snapshot back would overwrite the
   * newer list — the added indicator disappeared about 400 ms after the click.
   */
  const commitIndicators = useCallback(
    (mutate: (latest: IndicatorInstance[]) => IndicatorInstance[]) => {
      const next = mutate(loadStoredIndicators());
      userData.set(INDICATORS_KEY, JSON.stringify(serializeInstances(next)));
      setActiveIndicators(next);
    },
    [],
  );

  // Another device changed the placed indicators or the Volume toggle. Adopt
  // the stored value; do not write it back — that write would race the writer
  // that produced it.
  useEffect(
    () =>
      onKvChange((key) => {
        if (key === INDICATORS_KEY || key === VOLUME_REMOVED_KEY) {
          setActiveIndicators(loadStoredIndicators());
        }
      }),
    [],
  );

  const toggleIndicator = useCallback(
    (type: IndicatorType) => {
      commitIndicators((prev) => {
        const next = toggleInstance(prev, type);
        // Toggling Volume off must survive a reload too, not just removal by uid.
        if (type === "VOL") {
          if (next.some((instance) => instance.type === "VOL")) {
            userData.remove(VOLUME_REMOVED_KEY);
          } else {
            userData.set(VOLUME_REMOVED_KEY, "1");
          }
        }
        if (next.length > prev.length) {
          const known = new Set(prev.map((instance) => instance.uid));
          return next.map((instance) =>
            instance.type === type && !known.has(instance.uid)
              ? applyDefaultPreset(instance)
              : instance,
          );
        }
        return next;
      });
    },
    [commitIndicators],
  );
  const removeIndicator = useCallback(
    (uid: string) => {
      commitIndicators((prev) => {
        if (prev.some((instance) => instance.uid === uid && instance.type === "VOL")) {
          userData.set(VOLUME_REMOVED_KEY, "1");
        }
        return removeInstance(prev, uid);
      });
    },
    [commitIndicators],
  );
  const updateIndicatorParams = useCallback(
    (uid: string, patch: Record<string, number>) => {
      commitIndicators((prev) => updateInstanceParams(prev, uid, patch));
    },
    [commitIndicators],
  );
  const updateIndicatorPane = useCallback(
    (uid: string, pane: "above" | "below") => {
      commitIndicators((prev) => updateInstancePane(prev, uid, pane));
    },
    [commitIndicators],
  );
  const updateIndicator = useCallback(
    (uid: string, patch: Partial<Omit<IndicatorInstance, "uid" | "type">>) => {
      commitIndicators((prev) => updateInstance(prev, uid, patch));
    },
    [commitIndicators],
  );
  const addIndicator = useCallback(
    (type: IndicatorType, parentUid?: string) => {
      commitIndicators((prev) => {
        if (type === "VOL") userData.remove(VOLUME_REMOVED_KEY);
        const next = addInstance(prev, type, parentUid);
        if (next.length === prev.length) return next;
        const added = next[next.length - 1];
        return added
          ? next.map((instance) =>
              instance.uid === added.uid ? applyDefaultPreset(instance) : instance,
            )
          : next;
      });
    },
    [commitIndicators],
  );
  const duplicateIndicator = useCallback(
    (uid: string) => {
      commitIndicators((prev) => duplicateInstance(prev, uid));
    },
    [commitIndicators],
  );
  const reorderIndicator = useCallback(
    (uid: string, move: ZOrderMove) => {
      commitIndicators((prev) => reorderInstance(prev, uid, move));
    },
    [commitIndicators],
  );
  const setIndicators = useCallback(
    (instances: IndicatorInstance[]) => {
      // A loaded template defines the layout, Volume included or excluded.
      const next = sanitizeInstances(instances);
      commitIndicators(() => next);
      if (next.some((instance) => instance.type === "VOL")) {
        userData.remove(VOLUME_REMOVED_KEY);
      } else {
        userData.set(VOLUME_REMOVED_KEY, "1");
      }
    },
    [commitIndicators],
  );
  const clearIndicators = useCallback(() => {
    // Clearing means clearing: Volume must not reappear on the next load.
    commitIndicators(() => []);
    userData.set(VOLUME_REMOVED_KEY, "1");
  }, [commitIndicators]);

  const [activePlugins, setActivePlugins] = useState<string[]>(
    () => getChartPreferencesFromStorage().activePlugins,
  );
  const togglePlugin = useCallback((id: string) => {
    setActivePlugins((prev) => {
      const next = prev.includes(id) ? prev.filter((p) => p !== id) : [...prev, id];
      updateChartPreferences({ activePlugins: next });
      return next;
    });
  }, []);
  const setPlugins = useCallback((ids: string[]) => {
    setActivePlugins(ids);
    updateChartPreferences({ activePlugins: ids });
  }, []);
  const cycleMagnetMode = useCallback(() => {
    const order: MagnetMode[] = ["none", "weak", "strong"];
    const next = order[(order.indexOf(chartPrefs.magnetMode) + 1) % order.length] ?? "none";
    updateChartPreferences({ magnetMode: next });
  }, [chartPrefs.magnetMode]);

  // ── Drawings
  const [drawingTool, setDrawingTool] = useState<DrawingTool>("none");
  const {
    drawings,
    addDrawing,
    updateDrawing,
    updateDrawings,
    removeDrawing,
    removeDrawings,
    clearDrawings,
    undo: undoDrawing,
    redo: redoDrawing,
  } = useChartDrawings(selectedSymbol, timeframe);

  // ── Trading preferences
  const [oneClick, setOneClick] = useState(
    () => safeStorage.getItem("oneClickTrading") === "true",
  );
  const toggleOneClick = useCallback(() => {
    setOneClick((prev) => {
      const next = !prev;
      safeStorage.setItem("oneClickTrading", String(next));
      return next;
    });
  }, []);
  const { muted: soundMuted, toggleMute: toggleSoundMute, playTradeSound } = useTradeSound();

  // No analytics: a library must not ship telemetry into the host's bundle.
  // Hosts that want to track fills can listen for "order.filled" on their own
  // adapter's trading.subscribe().
  const onOrderSuccess = useCallback(() => {
    playTradeSound();
  }, [playTradeSound]);

  // ── Dialogs, owned here so any composition of panels gets them
  const [modifyingPosition, setModifyingPosition] = useState<Position | null>(null);
  const [modifyingOrder, setModifyingOrder] = useState<Order | null>(null);
  const [confirmOrder, setConfirmOrder] = useState<ConfirmOrderState>(null);
  const [confirmLoading, setConfirmLoading] = useState(false);

  const { data: symbols = [] } = useSymbols();
  const isFeedConnected = useIsFeedConnected();

  // Prime the active symbol with a fresh snapshot on switch so bid/ask appears
  // without waiting for the next tick.
  useEffect(() => {
    let cancelled = false;
    void api
      .getTick(selectedSymbol)
      .then((snapshot) => {
        if (cancelled || !snapshot) return;
        const bid = Number(snapshot.bid);
        const ask = Number(snapshot.ask);
        // A zero or non-finite quote is not written: the stream will fill it.
        if (!(bid > 0) || !(ask > 0)) return;
        updateTick(
          selectedSymbol,
          bid,
          ask,
          typeof snapshot.timestamp === "number" ? snapshot.timestamp : Date.now(),
        );
      })
      .catch(() => {
        // Ignore snapshot misses; the stream remains authoritative.
      });
    return () => {
      cancelled = true;
    };
  }, [selectedSymbol, updateTick]);

  const invalidateTrading = useCallback(() => {
    if (!effectiveAccountId) return;
    queryClient.invalidateQueries({ queryKey: ["orders", effectiveAccountId] });
    queryClient.invalidateQueries({ queryKey: ["positions", effectiveAccountId] });
  }, [effectiveAccountId, queryClient]);

  const requireTradingReady = useCallback((): string | null => {
    if (!effectiveAccountId) {
      if (isOcd) toast.warning("No trading account", "Select a trading account first");
      else toast.warning("No Account", "Select an account first");
      return null;
    }
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot trade while disconnected from the data feed");
      return null;
    }
    return effectiveAccountId;
  }, [effectiveAccountId, isFeedConnected, isOcd]);

  // Single submit path for the flows that bypass the usePlaceOrder mutation.
  // Toasts the reason and rethrows so callers can skip their success effects.
  const submitOrderDirect = useCallback(
    async (input: PlaceOrderInput) => {
      if (isOcd && !useTradingStore.getState().isReplaying) {
        const state = tradingStore.getState();
        const account = state.selected[0] ?? null;
        if (!account) {
          toast.warning("No trading account", "Select a trading account first");
          throw new Error("Trading is not ready");
        }
        if (!isFeedConnected) {
          toast.warning("No Data Feed", "Cannot trade while disconnected from the data feed");
          throw new Error("Trading is not ready");
        }
        if (input.accountId !== account) {
          const reason = "Order account does not match the selected trading account";
          toast.error("Order Failed", reason);
          throw new Error(reason);
        }
        const entry =
          input.type === "LIMIT"
            ? input.price
            : input.type === "STOP"
              ? input.stopPrice
              : undefined;
        const intent: SendIntent = {
          side: input.side === "BUY" ? "long" : "short",
          type: input.type.toLowerCase() as SendIntent["type"],
          lots: input.quantity,
          ...(entry != null ? { entry } : {}),
          ...(input.stopLoss != null ? { stop: input.stopLoss } : {}),
          ...(input.takeProfit != null ? { take: input.takeProfit } : {}),
        };
        const leg: SizedLeg = {
          account,
          label: state.accounts.find((row) => row.id === account)?.label || account,
          lots: input.quantity,
          riskAmount: 0,
          actualRisk: 0,
          error: null,
        };
        const result = await sendLeg(
          "",
          clientId(),
          input.symbol,
          intent,
          leg,
          fetch,
          undefined,
          uid(),
        );
        if (!result.ok) {
          toast.error("Order Failed", result.message);
          throw new Error(result.message);
        }
        void tradingStore.resync();
        return { id: "", accountId: account, symbolName: input.symbol } as unknown as Order;
      }
      if (useTradingStore.getState().isReplaying) {
        const price = replayCandlesRef.current?.at(-1)?.close;
        const timeMs = useTradingStore.getState().replayCursorTimestamp ?? Date.now();
        if (price == null) {
          const reason = "Replay has not revealed a price yet";
          toast.error("Order Failed", reason);
          throw new Error(reason);
        }
        const result = useReplayPaperStore.getState().place(input, price, timeMs);
        if (!result.ok) {
          toast.error("Order Failed", result.error);
          throw new Error(result.error);
        }
        toast.success("Paper Order Filled", `${input.side} ${input.quantity} ${input.symbol} @ ${price}`);
        return result.order;
      }
      const accountId = requireTradingReady();
      if (!accountId) throw new Error("Trading is not ready");
      if (input.accountId !== accountId) {
        const reason = "Order account does not match the active account";
        toast.error("Order Failed", reason);
        throw new Error(reason);
      }
      try {
        const order = await api.placeOrder(input);
        invalidateTrading();
        return order;
      } catch (err) {
        toast.error("Order Failed", getErrorMessage(err));
        throw err;
      }
    },
    [invalidateTrading, isFeedConnected, isOcd, requireTradingReady],
  );

  const modifyPositionLevels = useCallback(
    async (positionId: string, mods: { takeProfit?: number | null; stopLoss?: number | null }) => {
      if (isOcd && !useTradingStore.getState().isReplaying) {
        const account = tradingStore.getState().selected[0] ?? null;
        if (!account) {
          toast.warning("No trading account", "Select a trading account first");
          return;
        }
        if (!isFeedConnected) {
          toast.warning(
            "No Data Feed",
            "Cannot modify positions while disconnected from the data feed",
          );
          return;
        }
        try {
          await setProtection(account, positionId, mods.stopLoss, mods.takeProfit);
          const field = mods.takeProfit !== undefined ? "TP" : "SL";
          const price = mods.takeProfit !== undefined ? mods.takeProfit : mods.stopLoss;
          toast.success(`${field} Updated`, `${field} set to ${price}`);
          void tradingStore.resync();
        } catch (err) {
          toast.error("Modify Failed", getErrorMessage(err));
        }
        return;
      }
      if (useTradingStore.getState().isReplaying) {
        useReplayPaperStore.getState().setLevels(positionId, mods);
        const field = mods.takeProfit !== undefined ? "TP" : "SL";
        toast.success(`${field} Updated`, `${field} set on the paper position`);
        return;
      }
      if (!isFeedConnected) {
        toast.warning(
          "No Data Feed",
          "Cannot modify positions while disconnected from the data feed",
        );
        invalidateTrading();
        return;
      }
      try {
        await api.modifyPosition(positionId, mods);
        const field = mods.takeProfit !== undefined ? "TP" : "SL";
        const price = mods.takeProfit !== undefined ? mods.takeProfit : mods.stopLoss;
        toast.success(`${field} Updated`, `${field} set to ${price}`);
        invalidateTrading();
      } catch (err) {
        toast.error("Modify Failed", getErrorMessage(err));
        invalidateTrading();
      }
    },
    [invalidateTrading, isFeedConnected, isOcd],
  );

  const resolveOrderAccount = useCallback((): string | null => {
    if (isOcd) return requireTradingReady();
    if (useTradingStore.getState().isReplaying) {
      if (!activeAccountId) {
        toast.warning("No Account", "Select an account before placing orders");
        return null;
      }
      return activeAccountId;
    }
    return requireTradingReady();
  }, [activeAccountId, isOcd, requireTradingReady]);

  // Chart context-menu orders always route through the confirm dialog, so a
  // stray right-click can never place one directly.
  const quickOrder = useCallback(
    (side: "BUY" | "SELL", type: "LIMIT" | "STOP", price: number) => {
      const accountId = resolveOrderAccount();
      if (!accountId) return;
      const input: PlaceOrderInput = {
        accountId,
        symbol: selectedSymbol,
        side,
        type,
        quantity: 1,
        ...(type === "LIMIT" ? { price } : { stopPrice: price }),
      };
      setConfirmOrder({ ...input, source: "chart", _submit: () => submitOrderDirect(input) });
    },
    [resolveOrderAccount, selectedSymbol, submitOrderDirect],
  );

  // 61.15: a price click everywhere (chart, depth, ladder) opens the same
  // prefilled preview; nothing is sent until the owner confirms.
  const previewPriceOrder = useCallback(
    (side: "BUY" | "SELL", price: number, source = "price") => {
      const accountId = resolveOrderAccount();
      if (!accountId) return;
      const input: PlaceOrderInput = {
        accountId,
        symbol: selectedSymbol,
        side,
        type: "LIMIT",
        quantity: 0.1,
        price,
      };
      setConfirmOrder({ ...input, source, _submit: () => submitOrderDirect(input) });
    },
    [resolveOrderAccount, selectedSymbol, submitOrderDirect],
  );

  const instantOrderInFlight = useRef(false);
  const instantPriceOrder = useCallback(
    (side: "BUY" | "SELL", price: number) => {
      if (instantOrderInFlight.current) return;
      const accountId = resolveOrderAccount();
      if (!accountId) return;
      const input: PlaceOrderInput = {
        accountId,
        symbol: selectedSymbol,
        side,
        type: "LIMIT",
        quantity: 0.1,
        price,
      };
      instantOrderInFlight.current = true;
      void submitOrderDirect(input)
        .then(() => onOrderSuccess())
        .catch(() => {
          // Already reported by submitOrderDirect.
        })
        .finally(() => {
          instantOrderInFlight.current = false;
        });
    },
    [resolveOrderAccount, selectedSymbol, submitOrderDirect, onOrderSuccess],
  );

  const recordConfirmedOrder = useCallback(
    (order: NonNullable<ConfirmOrderState>) => {
      // Replay paper lives only in memory; writing a persistent journal row
      // under the live account would be a false record. Broker journals are
      // written by the server when its events arrive.
      if (isOcd || useTradingStore.getState().isReplaying) return;
      const quote = ticks[order.symbol];
      const entryPrice =
        order.price ?? order.stopPrice ?? (order.side === "BUY" ? quote?.ask : quote?.bid);
      void api
        .createJournalEntry({
          accountId: order.accountId,
          symbolName: order.symbol,
          side: order.side,
          ...(entryPrice != null && Number.isFinite(entryPrice) ? { entryPrice } : {}),
          tags: ["confirm"],
          notes: `Order sent after Confirm (${order.source ?? "ticket"})`,
        })
        .then(() => queryClient.invalidateQueries({ queryKey: ["journal", order.accountId] }))
        .catch(() => {
          // The order is already sent; a journal write failure must not hide it.
        });
    },
    [isOcd, queryClient, ticks],
  );

  // ── Candles: small first paint, deeper history a beat later
  const chartKey = `${selectedSymbol}:${timeframe}`;
  const firstPaintCandleLimit = useMemo(
    () => (typeof window !== "undefined" && window.innerWidth < 768 ? 500 : 400),
    [],
  );
  const [deepenedFor, setDeepenedFor] = useState<string | null>(null);
  const candleLimit =
    deepenedFor === chartKey ? deepLimitFor(timeframe) : firstPaintCandleLimit;
  useEffect(() => {
    const timer = window.setTimeout(() => setDeepenedFor(chartKey), 400);
    return () => window.clearTimeout(timer);
  }, [chartKey]);

  const { data: candles = [] } = useCandles(selectedSymbol, timeframe, candleLimit, replayVersion);
  const { replayCandles, replayTradeEvents } = useReplayChartData(legacyAccountId, timeframe);
  useEffect(() => {
    replayCandlesRef.current = replayCandles;
  }, [replayCandles]);
  // One clock for the whole terminal: the cursor lives in the global store and
  // this is the only hook that advances it, so every mounted chart shows the
  // same moment. The default layouts mount a single chart today; adding a
  // second needs no extra replay wiring.
  useReplayPlayback(isOcd ? "" : (activeAccountId ?? ""));

  // ── Replay paper account ───────────────────────────────────
  // Trading inside a replay must not touch the live demo engine, and every
  // position/trade disappears with the session.
  const paperTrades = useReplayPaperStore((s) => s.trades);
  const replayCursor = useTradingStore((s) => s.replayCursorTimestamp);
  const wasReplayingRef = useRef(false);
  useEffect(() => {
    if (isReplaying && !wasReplayingRef.current) useReplayPaperStore.getState().reset();
    wasReplayingRef.current = isReplaying;
  }, [isReplaying]);

  const replayLastClose = replayCandles?.at(-1)?.close ?? null;
  useEffect(() => {
    if (!isReplaying || replayLastClose == null) return;
    useReplayPaperStore
      .getState()
      .mark(selectedSymbol, replayLastClose, replayCursor ?? Date.now());
  }, [isReplaying, replayLastClose, selectedSymbol, replayCursor]);

  const { data: livePositions = [] } = usePositions(legacyAccountId);
  const { data: liveOrders = [] } = useOrders(legacyAccountId);
  const brokerPositions = useMemo<Position[]>(() => {
    if (!isOcd) return [];
    const rows: Position[] = [];
    for (const id of broker.selected) {
      for (const position of broker.positions[id] ?? []) {
        rows.push({
          id: position.id,
          accountId: id,
          symbolName: position.symbol,
          side: position.side.toLowerCase() === "sell" ? "SHORT" : "LONG",
          quantity: position.lots,
          entryPrice: position.entry,
          unrealizedPnl: 0,
          margin: 0,
          openedAt: new Date(
            position.openedAt < 1_000_000_000_000 ? position.openedAt * 1000 : position.openedAt,
          ).toISOString(),
          takeProfit: position.take,
          stopLoss: position.stop,
        });
      }
    }
    return rows;
  }, [broker, isOcd]);
  const brokerOrders = useMemo<Order[]>(() => {
    if (!isOcd) return [];
    const rows: Order[] = [];
    for (const id of broker.selected) {
      for (const order of broker.orders[id] ?? []) {
        rows.push({
          id: order.id,
          accountId: id,
          symbolName: order.symbol,
          side: order.side.toUpperCase() === "SELL" ? "SELL" : "BUY",
          type:
            order.kind.toUpperCase() === "LIMIT"
              ? "LIMIT"
              : order.kind.toUpperCase() === "STOP"
                ? "STOP"
                : "MARKET",
          quantity: order.lots,
          price: order.price,
          stopPrice: null,
          takeProfit: order.take,
          stopLoss: order.stop,
          status: order.status.toUpperCase() === "WORKING" ? "PENDING" : order.status.toUpperCase(),
          filledQuantity: 0,
          avgFillPrice: null,
          comment: null,
          createdAt: new Date(0).toISOString(),
          updatedAt: new Date(0).toISOString(),
        });
      }
    }
    return rows;
  }, [broker, isOcd]);
  const positions = useMemo(
    () =>
      isOcd
        ? brokerPositions
        : isReplaying
          ? paperTrades
              .filter((trade) => trade.exitPrice == null)
              .map((trade) => paperPosition(trade, activeAccountId ?? "replay"))
          : livePositions,
    [isOcd, brokerPositions, isReplaying, paperTrades, activeAccountId, livePositions],
  );
  const orders = useMemo(
    () => (isOcd ? brokerOrders : isReplaying ? paperOrders(paperTrades) : liveOrders),
    [isOcd, brokerOrders, isReplaying, paperTrades, liveOrders],
  );
  const positionPnl = useMemo(
    () => positions.reduce((sum, position) => sum + (position.unrealizedPnl || 0), 0),
    [positions],
  );
  const chartPositions = chartPrefs.overlayPositionsOnChart ? positions : [];
  const chartOrders = chartPrefs.overlayPositionsOnChart ? orders : [];

  const { data: journalData, isLoading: journalLoading } = useJournalEntries(activeAccountId);
  const createJournalMutation = useCreateJournalEntry();
  const updateJournalMutation = useUpdateJournalEntry();
  const deleteJournalMutation = useDeleteJournalEntry();

  const createJournal = useCallback(
    (data: CreateJournalEntryInput) =>
      createJournalMutation.mutate(data, {
        onSuccess: () => toast.success("Journal", "Entry saved"),
        onError: (err: unknown) => toast.error("Journal", getErrorMessage(err)),
      }),
    [createJournalMutation],
  );
  const updateJournal = useCallback(
    (id: string, data: UpdateJournalEntryInput) =>
      updateJournalMutation.mutate(
        { id, accountId: activeAccountId ?? "", ...data },
        {
          onSuccess: () => toast.success("Journal", "Entry updated"),
          onError: (err: unknown) => toast.error("Journal", getErrorMessage(err)),
        },
      ),
    [activeAccountId, updateJournalMutation],
  );
  const deleteJournal = useCallback(
    (id: string) =>
      deleteJournalMutation.mutate(
        { id, accountId: activeAccountId ?? "" },
        {
          onSuccess: () => toast.success("Journal", "Entry deleted"),
          onError: (err: unknown) => toast.error("Journal", getErrorMessage(err)),
        },
      ),
    [activeAccountId, deleteJournalMutation],
  );

  // ── Position and order actions, so a standalone table can act on its own
  const closePositionMutation = useClosePosition();
  const closeAllMutation = useCloseAllPositions();
  const cancelOrderMutation = useCancelOrder();

  const closePosition = useCallback(
    (positionId: string, quantity?: number) => {
      if (isOcd && !useTradingStore.getState().isReplaying) {
        const account = tradingStore.getState().selected[0] ?? null;
        if (!account) {
          toast.warning("No trading account", "Select a trading account first");
          return;
        }
        void closeBrokerPosition(account, positionId, quantity ?? null)
          .then(() => {
            toast.success(
              quantity != null ? "Partial Close" : "Position Closed",
              quantity != null ? `Closed ${quantity} lot(s)` : "Position has been closed",
            );
            return tradingStore.resync();
          })
          .catch((err: unknown) => toast.error("Close Failed", getErrorMessage(err)));
        return;
      }
      if (useTradingStore.getState().isReplaying) {
        useReplayPaperStore.getState().close(positionId, quantity ?? null, replayTimeMs());
        toast.success(
          quantity != null ? "Paper Partial Close" : "Paper Position Closed",
          quantity != null ? `Closed ${quantity} lot(s)` : "Paper position has been closed",
        );
        return;
      }
      const accountId = requireTradingReady();
      if (!accountId || closePositionMutation.isPending) return;
      closePositionMutation.mutate(
        { positionId, accountId, ...(quantity != null ? { quantity } : {}) },
        {
          onSuccess: () =>
            toast.success(
              quantity != null ? "Partial Close" : "Position Closed",
              quantity != null ? `Closed ${quantity} lot(s)` : "Position has been closed",
            ),
          onError: (err: unknown) => toast.error("Close Failed", getErrorMessage(err)),
        },
      );
    },
    [closePositionMutation, isOcd, requireTradingReady],
  );

  const closeAllPositions = useCallback(() => {
    if (isOcd && !useTradingStore.getState().isReplaying) {
      const state = tradingStore.getState();
      const account = state.selected[0] ?? null;
      if (!account) {
        toast.warning("No trading account", "Select a trading account first");
        return;
      }
      const rows = state.positions[account] ?? [];
      void Promise.all(rows.map((row) => closeBrokerPosition(account, row.id, null)))
        .then(() => {
          toast.success("Positions Closed", "All positions have been closed");
          return tradingStore.resync();
        })
        .catch((err: unknown) => toast.error("Close All Failed", getErrorMessage(err)));
      return;
    }
    if (useTradingStore.getState().isReplaying) {
      useReplayPaperStore.getState().closeAll(replayTimeMs());
      toast.success("Paper Positions Closed", "All paper positions have been closed");
      return;
    }
    const accountId = requireTradingReady();
    if (!accountId || closeAllMutation.isPending) return;
    closeAllMutation.mutate(accountId, {
      onSuccess: () => toast.success("Positions Closed", "All positions have been closed"),
      onError: (err: unknown) => toast.error("Close All Failed", getErrorMessage(err)),
    });
  }, [closeAllMutation, isOcd, requireTradingReady]);

  const cancelOrder = useCallback(
    (orderId: string) => {
      if (isOcd && !useTradingStore.getState().isReplaying) {
        const account = tradingStore.getState().selected[0] ?? null;
        if (!account) {
          toast.warning("No trading account", "Select a trading account first");
          return;
        }
        void cancelBrokerOrder(account, orderId)
          .then(() => {
            toast.info("Order Cancelled", "Pending order has been cancelled");
            return tradingStore.resync();
          })
          .catch((err: unknown) => toast.error("Cancel Failed", getErrorMessage(err)));
        return;
      }
      if (useTradingStore.getState().isReplaying) {
        toast.info("Replay Orders Fill Instantly", "There is no pending order to cancel");
        return;
      }
      const accountId = requireTradingReady();
      if (!accountId || cancelOrderMutation.isPending) return;
      cancelOrderMutation.mutate(
        { orderId, accountId },
        {
          onSuccess: () => toast.info("Order Cancelled", "Pending order has been cancelled"),
          onError: (err: unknown) => toast.error("Cancel Failed", getErrorMessage(err)),
        },
      );
    },
    [cancelOrderMutation, isOcd, requireTradingReady],
  );

  const account = useTradingStore((s) => s.accounts.find((a) => a.id === effectiveAccountId));
  const liveCandleUpdates = useTradingStore((s) => s.liveCandleUpdates);
  const liveCandle = liveCandleUpdates[chartKey];
  const tick = ticks[selectedSymbol];
  const symbolInfo = symbols.find((s) => s.name === selectedSymbol) as Symbol | undefined;
  const pipDigits = useMemo(
    () => getPipDigits(symbolInfo, selectedSymbol),
    [symbolInfo, selectedSymbol],
  );
  const isDark = !appLight;

  const value: TerminalContextValue = {
    selectedSymbol,
    setSelectedSymbol,
    symbols,
    symbolInfo,
    pipDigits,
    tick,
    ticks,
    isDark,

    timeframe,
    setTimeframe,

    candles,
    liveCandle,
    replayCandles,
    replayTradeEvents,
    isReplaying,

    chartPrefs,
    activeIndicators,
    toggleIndicator,
    removeIndicator,
    updateIndicatorParams,
    updateIndicatorPane,
    updateIndicator,
    addIndicator,
    duplicateIndicator,
    reorderIndicator,
    setIndicators,
    clearIndicators,
    activePlugins,
    togglePlugin,
    setPlugins,
    cycleMagnetMode,

    drawingTool,
    setDrawingTool,
    drawings,
    addDrawing,
    updateDrawing,
    updateDrawings,
    removeDrawing,
    removeDrawings,
    clearDrawings,
    undoDrawing,
    redoDrawing,

    activeAccountId: effectiveAccountId,
    account,
    positions,
    orders,
    positionPnl,
    chartPositions,
    chartOrders,
    isFeedConnected,

    oneClick,
    toggleOneClick,
    soundMuted,
    toggleSoundMute,
    onOrderSuccess,
    requestOrderConfirmation: setConfirmOrder,
    submitOrderDirect,
    quickOrder,
    previewPriceOrder,
    instantPriceOrder,
    modifyPositionLevels,
    editPosition: setModifyingPosition,
    editOrder: setModifyingOrder,
    closePosition,
    closeAllPositions,
    cancelOrder,

    journalEntries: (journalData?.entries ?? []) as TerminalContextValue["journalEntries"],
    journalLoading,
    createJournal,
    updateJournal,
    deleteJournal,
  };

  return (
    <TerminalContext.Provider value={value}>
      {children}

      {/* Dialogs live with the state so any composition of panels gets them. */}
      <PositionModifyDialog
        key={modifyingPosition?.id ?? "no-position"}
        position={modifyingPosition}
        onClose={() => setModifyingPosition(null)}
        onSaved={() => setModifyingPosition(null)}
        tick={tick}
        isFeedConnected={isFeedConnected}
      />
      <OrderModifyDialog
        key={modifyingOrder?.id ?? "no-order"}
        order={modifyingOrder}
        onClose={() => setModifyingOrder(null)}
        onSaved={() => setModifyingOrder(null)}
        tick={tick}
      />
      <OrderConfirmDialog
        isOpen={!!confirmOrder}
        order={confirmOrder}
        onConfirm={() => {
          const order = confirmOrder;
          if (!order?._submit) return;
          setConfirmLoading(true);
          order
            ._submit()
            .then(() => {
              onOrderSuccess();
              recordConfirmedOrder(order);
            })
            .catch(() => {
              // Submit paths toast their own reason; swallow so the rejection
              // never escapes as an unhandled promise.
            })
            .finally(() => {
              setConfirmLoading(false);
              setConfirmOrder(null);
            });
        }}
        onCancel={() => setConfirmOrder(null)}
        loading={confirmLoading}
        tick={tick}
        symbolInfo={symbolInfo}
      />
    </TerminalContext.Provider>
  );
}

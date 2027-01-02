import { lazy, Suspense, useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  Minus,
  Plus,
  TrendingUp,
  TrendingDown,
  AlertTriangle,
  Zap,
  Volume2,
  VolumeX,
} from "lucide-react";
import { useAuthStore, useTradingStore } from "../../services/store.tsx";
import { usePlaceOrder } from "../../services/queries.ts";
import { readTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { Button } from "../../components/ui/button.tsx";
import {
  DisconnectedTradingBanner,
  useFeedDown,
} from "../../components/ConnectionIndicator.tsx";
import type { PlaceOrderInput } from "../../services/schemas.ts";
import { toast } from "../../services/toast.ts";
import { formatCurrency, formatNumber, cn } from "../../lib/utils.ts";

import type { ConfirmOrderState } from "../../terminal/use-terminal.ts";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { tradingStore } from "../../lib/trading-store.ts";
import { clientId, report } from "../../lib/trade-actions.ts";
import { sendLeg, type SendIntent, type SizedLeg } from "../../lib/trade-send.ts";
import { uid } from "../../lib/uid.ts";
import { tradingApi, type TradingState } from "../../ocd/trading.ts";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";
import { TRADING_STATE_EVENT, TradingLockControl } from "../../ocd/TradingLockControl.tsx";

type ConfirmableOrder = NonNullable<ConfirmOrderState>;

// The Hyperliquid ticket (fees, leverage, margin mode) is loaded on demand so
// it never reaches the default demo bundle.
const HlOrderPanel = lazy(() =>
  import("../../hyperliquid/ui/HlOrderPanel.tsx").then((m) => ({ default: m.HlOrderPanel })),
);

export interface OrderPanelProps {
  symbol: string;
  symbolInfo?: {
    name?: string;
    description?: string;
    pipSize?: number;
    pricescale?: number;
    contractSize?: number;
    marginPercent?: number;
    commission?: number;
    [k: string]: unknown;
  };
  tick?: { bid: number; ask: number; timestamp: number };
  accountId: string | null;
  oneClick?: boolean;
  onToggleOneClick?: () => void;
  onConfirmOrder?: (order: ConfirmableOrder) => void;
  accountBalance?: number;
  isFeedConnected?: boolean;
  soundMuted?: boolean;
  onToggleMute?: () => void;
  onOrderSuccess?: () => void;
}

/** The order ticket: the Hyperliquid variant when that adapter is installed, else the generic one. */
export function OrderPanel(props: OrderPanelProps) {
  if (isHyperliquidMode()) {
    return (
      <Suspense fallback={null}>
        <HlOrderPanel {...props} />
      </Suspense>
    );
  }
  return <GenericOrderPanel {...props} />;
}

function GenericOrderPanel({
  symbol,
  symbolInfo,
  tick,
  accountId,
  oneClick,
  onToggleOneClick,
  onConfirmOrder,
  accountBalance,
  isFeedConnected = true,
  soundMuted,
  onToggleMute,
  onOrderSuccess,
}: OrderPanelProps) {
  const isDemo = useAuthStore((s) => s.isDemo);
  const isOcd = import.meta.env.VITE_OCD === "1";
  const isReplaying = useTradingStore((s) => s.isReplaying);
  // The banner follows a 2 s debounce; the trade button follows the socket
  // itself, so a blip never paints "Data Feed Disconnected" (28.2).
  const feedDown = useFeedDown();
  const [side, setSide] = useState<"BUY" | "SELL">("BUY");
  const [orderType, setOrderType] = useState<"MARKET" | "LIMIT" | "STOP">("MARKET");
  const [quantity, setQuantity] = useState(() => {
    const prefs = readTraderPrefs();
    const raw = prefs.defaultQty;
    if (raw) {
      const n = parseFloat(raw);
      if (Number.isFinite(n) && n > 0) return String(Math.round(n * 100) / 100);
    }
    return "0.1";
  });
  const [price, setPrice] = useState("");
  const [stopPrice, setStopPrice] = useState("");
  const [takeProfit, setTakeProfit] = useState("");
  const [stopLoss, setStopLoss] = useState("");

  const placeOrder = usePlaceOrder();
  const trading = useSyncExternalStore(
    tradingStore.subscribe,
    tradingStore.getState,
    tradingStore.getState,
  );
  const brokerAccounts = isOcd
    ? trading.accounts.filter((account) => account.platform !== "paper")
    : trading.accounts;
  const selectedId = trading.selected[0] ?? null;
  const selectedAccount = selectedId
    ? (brokerAccounts.find((account) => account.id === selectedId) ??
      trading.accounts.find((account) => account.id === selectedId) ??
      null)
    : null;
  const noBrokerAccount = isOcd && brokerAccounts.length === 0;
  const serverSelected = selectedId != null;
  const paperAccount = selectedAccount?.platform === "paper";
  const serverRoute =
    serverSelected && selectedAccount != null && !paperAccount && !isReplaying;
  const effectiveAccountId = serverRoute ? selectedId : accountId;
  const [remoteCheck, setRemoteCheck] = useState<{
    id: string;
    state: TradingState | null;
  } | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const sendAttempt = useRef<{ signature: string; sendId: string } | null>(null);

  useEffect(() => {
    if (import.meta.env.VITE_OCD !== "1") return;
    if (tradingStore.getState().accounts.length === 0) void tradingStore.start();
  }, []);

  useEffect(() => {
    if (!serverRoute || !selectedId) return;
    let cancelled = false;
    const refresh = () => {
      void tradingApi
        .state("")
        .then((next) => {
          if (!cancelled) setRemoteCheck({ id: selectedId, state: next });
        })
        .catch(() => {
          if (!cancelled) setRemoteCheck({ id: selectedId, state: null });
        });
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") refresh();
    };
    refresh();
    const timer = window.setInterval(refresh, 2_500);
    window.addEventListener("focus", refresh);
    window.addEventListener(TRADING_STATE_EVENT, refresh);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
      window.removeEventListener(TRADING_STATE_EVENT, refresh);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [selectedId, serverRoute]);

  const remoteInfo = remoteCheck && remoteCheck.id === selectedId ? remoteCheck : null;
  const remote = remoteInfo?.state ?? null;

  let disabledReason: string | null = null;
  if (serverSelected && !isReplaying) {
    if (!selectedAccount) disabledReason = "Selected account is not available";
    else if (selectedAccount.tradingEnabled === false) {
      disabledReason = `Trading is off for ${selectedAccount.label || selectedAccount.id}`;
    } else if (selectedAccount.status && selectedAccount.status !== "connected") {
      disabledReason = selectedAccount.statusReason || `Account is ${selectedAccount.status}`;
    } else if (selectedId) {
      const error = trading.accountErrors?.[selectedId];
      if (error) disabledReason = error;
    }
    if (!disabledReason && serverRoute) {
      if (remoteInfo && !remote) disabledReason = "Trading status unavailable";
      else if (!remote) disabledReason = "Checking trading status…";
      else if (remote.killSwitch === true) disabledReason = "Kill switch is on";
      else if (remote.pinSet === false) disabledReason = "No trading PIN set";
      else if (remote.unlocked === false) {
        disabledReason = "Trading is locked — unlock with your PIN";
      } else if (selectedAccount.mode === "live") {
        disabledReason = "Live account stays read-only until 57.7";
      }
    }
  }
  const isPending = submitting || placeOrder.isPending;

  const handleSubmit = () => {
    if (!isFeedConnected) {
      toast.warning("No Data Feed", "Cannot place orders while disconnected from the data feed");
      return;
    }
    if (disabledReason) {
      toast.warning("Trading Disabled", disabledReason);
      return;
    }
    if (!effectiveAccountId) {
      toast.warning("No Account", "Please select a trading account first");
      return;
    }
    const qty = parseFloat(quantity);
    if (isNaN(qty) || qty <= 0) {
      toast.warning("Invalid Quantity", "Quantity must be a positive number");
      return;
    }
    if (qty > 1000) {
      toast.warning("Invalid Quantity", "Maximum quantity is 1000 lots");
      return;
    }
    if (orderType === "LIMIT" && (!price || isNaN(parseFloat(price)) || parseFloat(price) <= 0)) {
      toast.warning("Missing Price", "Limit orders require a valid price");
      return;
    }
    if (
      orderType === "STOP" &&
      (!stopPrice || isNaN(parseFloat(stopPrice)) || parseFloat(stopPrice) <= 0)
    ) {
      toast.warning("Missing Stop Price", "Stop orders require a valid stop price");
      return;
    }
    const effectiveType = orderType;

    const account = effectiveAccountId;
    const input: PlaceOrderInput = {
      accountId: account,
      symbol,
      side,
      type: effectiveType as PlaceOrderInput["type"],
      quantity: qty,
    };

    if (orderType === "LIMIT" && price) input.price = parseFloat(price);
    if (orderType === "STOP" && stopPrice) input.stopPrice = parseFloat(stopPrice);
    if (takeProfit) input.takeProfit = parseFloat(takeProfit) || undefined;
    if (stopLoss) input.stopLoss = parseFloat(stopLoss) || undefined;

    const submitServer = async () => {
      setSubmitting(true);
      setSubmitError(null);
      try {
        const entry =
          orderType === "LIMIT"
            ? parseFloat(price)
            : orderType === "STOP"
              ? parseFloat(stopPrice)
              : undefined;
        const intent: SendIntent = {
          side: side === "BUY" ? "long" : "short",
          type: effectiveType.toLowerCase() as SendIntent["type"],
          ...(entry != null ? { entry } : {}),
          ...(stopLoss ? { stop: parseFloat(stopLoss) } : {}),
          ...(takeProfit ? { take: parseFloat(takeProfit) } : {}),
          lots: qty,
        };
        const leg: SizedLeg = {
          account,
          label: selectedAccount?.label || account,
          lots: qty,
          riskAmount: 0,
          actualRisk: 0,
          error: null,
        };
        const signature = JSON.stringify({ account, symbol, intent });
        const attempt =
          sendAttempt.current?.signature === signature
            ? sendAttempt.current
            : { signature, sendId: uid() };
        sendAttempt.current = attempt;
        const result = await sendLeg(
          "",
          clientId(),
          symbol,
          intent,
          leg,
          fetch,
          undefined,
          attempt.sendId,
        );
        report([result], symbol, intent);
        if (!result.ok) {
          setSubmitError(result.message);
          throw new Error(result.message);
        }
        sendAttempt.current = null;
        void tradingStore.resync();
        onOrderSuccess?.();
        return result;
      } finally {
        setSubmitting(false);
      }
    };

    const submitLocal = () => {
      setSubmitError(null);
      return placeOrder.mutateAsync(input, {
        onSuccess: () => {
          toast.success("Order Sent", `${side} ${qty} ${symbol} (${effectiveType})`);
          onOrderSuccess?.();
        },
        onError: (err: unknown) => {
          const e = err as {
            error?: { code?: string; message?: string };
            message?: string;
            code?: string;
          };
          const code = e?.error?.code ?? e?.code;
          const msg = e?.error?.message || e?.message || "Failed to place order";
          if (code === "ACCOUNT_PASSED") {
            toast.success("Account Passed!", msg);
          } else if (code === "ACCOUNT_FAILED") {
            toast.error("Account Failed", msg);
          } else if (code === "REQUEST_TIMEOUT") {
            toast.error(
              "Order Timed Out",
              "The server didn't respond in time. Check your connection and try again.",
            );
          } else {
            toast.error("Order Failed", msg);
          }
        },
      });
    };

    const doSubmit = isReplaying ? submitLocal : serverRoute || isOcd ? submitServer : submitLocal;

    if (oneClick && orderType === "MARKET") {
      doSubmit().catch(() => {});
      return;
    }

    if (onConfirmOrder) {
      onConfirmOrder({
        accountId: account,
        symbol,
        side,
        type: effectiveType,
        quantity: qty,
        price: input.price,
        stopPrice: input.stopPrice,
        takeProfit: input.takeProfit,
        stopLoss: input.stopLoss,
        _submit: doSubmit,
      });
      return;
    }

    // onError already toasts the reason — absorb the rejection so it does not
    // surface as an unhandled promise.
    doSubmit().catch(() => {});
  };

  const quickQty = [0.01, 0.05, 0.1, 0.5, 1.0];

  if (noBrokerAccount) {
    return (
      <div className="flex flex-col h-full" data-testid="order-form">
        <div className="flex items-center justify-between px-3 py-2 border-b border-outline bg-card">
          <div className="flex items-center gap-1.5">
            <TradingLockControl variant="panel" />
            <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
              New Order
            </h3>
          </div>
          <span className="text-xs font-semibold">{symbol}</span>
        </div>
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-4 text-center">
          <p className="text-xs text-muted-foreground">No trading account.</p>
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label="Open Trading accounts"
            onClick={() =>
              window.dispatchEvent(
                new CustomEvent(OPEN_CHART_SETTINGS, { detail: "accounts", cancelable: true }),
              )
            }
          >
            Open Trading accounts
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-col h-full" data-testid="order-form">
      <div className="flex items-center justify-between px-3 py-2 border-b border-outline bg-card">
        <div className="flex items-center gap-1.5">
          <TradingLockControl variant="panel" />
          <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
            New Order
          </h3>
        </div>
        <div className="flex items-center gap-2">
          <button
            onClick={onToggleMute}
            className={cn(
              "flex items-center gap-1 px-1.5 py-0.5 rounded-control text-[9px] font-medium border transition-colors",
              !soundMuted
                ? "bg-accent/15 text-accent border-outline"
                : "text-muted-foreground border-outline hover:bg-secondary",
            )}
            title={soundMuted ? "Unmute trade sounds" : "Mute trade sounds"}
          >
            {soundMuted ? <VolumeX className="h-2.5 w-2.5" /> : <Volume2 className="h-2.5 w-2.5" />}
          </button>
          <button
            onClick={onToggleOneClick}
            className={cn(
              "flex items-center gap-1 px-1.5 py-0.5 rounded-control text-[9px] font-medium border transition-colors",
              oneClick
                ? "bg-buy/15 text-buy border-outline"
                : "text-muted-foreground border-outline hover:bg-secondary",
            )}
            title="One-click trading: skip confirmation for market orders"
          >
            <Zap className="h-2.5 w-2.5" />
            1-Click
          </button>
          <span className="text-xs font-semibold">{symbol}</span>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto p-3 space-y-3">
        {isOcd && brokerAccounts.length > 0 && (
          <div>
            <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
              Trading account
            </label>
            <select
              aria-label="Trading account"
              value={selectedId ?? ""}
              onChange={(event) => {
                tradingStore.select([event.target.value]);
              }}
              className="mt-1 w-full rounded-control border border-outline bg-transparent px-2 py-1 text-xs"
            >
              {brokerAccounts.map((account) => (
                <option key={account.id} value={account.id}>
                  {account.label || account.id}
                </option>
              ))}
            </select>
            <p className="mt-1 truncate text-[11px] font-medium text-foreground">
              {selectedAccount?.label || selectedId}
            </p>
          </div>
        )}
        {/* Side */}
        <div className="grid grid-cols-2 gap-1">
          <Button
            variant={side === "BUY" ? "buy" : "outline"}
            size="sm"
            onClick={() => setSide("BUY")}
            className="text-xs"
          >
            <TrendingUp className="icon-xs mr-1" />
            BUY {tick ? formatNumber(tick.ask, 5) : ""}
          </Button>
          <Button
            variant={side === "SELL" ? "sell" : "outline"}
            size="sm"
            onClick={() => setSide("SELL")}
            className="text-xs"
          >
            <TrendingDown className="icon-xs mr-1" />
            SELL {tick ? formatNumber(tick.bid, 5) : ""}
          </Button>
        </div>

        {/* Order Type */}
        <div>
          <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
            Order Type
          </label>
          <div className="grid grid-cols-3 gap-1 mt-1">
            {(["MARKET", "LIMIT", "STOP"] as const).map((t) => (
              <button
                key={t}
                onClick={() => setOrderType(t)}
                className={cn(
                  "px-1 py-1 text-[10px] rounded-control border border-outline",
                  t === orderType
                    ? "bg-primary text-primary-foreground border-outline"
                    : "hover:bg-secondary",
                )}
              >
                {t.replace("_", " ")}
              </button>
            ))}
          </div>
        </div>

        {/* Quantity */}
        <div>
          <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
            Volume (lots)
          </label>
          <div className="flex items-center gap-1 mt-1">
            <button
              onClick={() =>
                setQuantity((v) => String(Math.max(0.01, parseFloat(v) - 0.01).toFixed(2)))
              }
              className="px-2 py-1 rounded-control bg-secondary hover:bg-border"
            >
              <Minus className="icon-xs" />
            </button>
            <input
              type="number"
              value={quantity}
              onChange={(e) => setQuantity(e.target.value)}
              className="flex-1 text-center text-sm font-mono"
              step="0.01"
              min="0.01"
            />
            <button
              onClick={() => setQuantity((v) => String((parseFloat(v) + 0.01).toFixed(2)))}
              className="px-2 py-1 rounded-control bg-secondary hover:bg-border"
            >
              <Plus className="icon-xs" />
            </button>
          </div>
          <div className="flex gap-1 mt-1">
            {quickQty.map((q) => (
              <button
                key={q}
                onClick={() => setQuantity(String(q))}
                className={cn(
                  "flex-1 text-[10px] py-0.5 rounded-control border border-outline",
                  parseFloat(quantity) === q ? "bg-secondary" : "hover:bg-secondary/50",
                )}
              >
                {q}
              </button>
            ))}
          </div>
        </div>

        {orderType === "LIMIT" && (
          <div>
            <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
              Price
            </label>
            <input
              type="number"
              value={price}
              onChange={(e) => setPrice(e.target.value)}
              placeholder={tick ? formatNumber(side === "BUY" ? tick.ask : tick.bid, 5) : ""}
              className="w-full mt-1 text-sm font-mono"
              step="0.00001"
            />
          </div>
        )}

        {orderType === "STOP" && (
          <div>
            <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
              Stop Price
            </label>
            <input
              type="number"
              value={stopPrice}
              onChange={(e) => setStopPrice(e.target.value)}
              className="w-full mt-1 text-sm font-mono"
              step="0.00001"
            />
          </div>
        )}

        {/* TP / SL */}
        <div className="grid grid-cols-2 gap-2">
          <div>
            <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
              Take Profit
            </label>
            <input
              type="number"
              value={takeProfit}
              onChange={(e) => setTakeProfit(e.target.value)}
              className="w-full mt-1 text-sm font-mono"
              step="0.00001"
            />
          </div>
          <div>
            <label className="text-[10px] text-muted-foreground uppercase tracking-wider">
              Stop Loss
            </label>
            <input
              type="number"
              value={stopLoss}
              onChange={(e) => setStopLoss(e.target.value)}
              className="w-full mt-1 text-sm font-mono"
              step="0.00001"
            />
          </div>
        </div>

        {/* Risk-per-trade display */}
        {(() => {
          const slVal = parseFloat(stopLoss);
          const tpVal = parseFloat(takeProfit);
          const qtyVal = parseFloat(quantity) || 0;
          const contractSize = symbolInfo?.contractSize || 100000;
          const currentPrice = tick ? (side === "BUY" ? tick.ask : tick.bid) : null;

          if (!currentPrice || !slVal || qtyVal <= 0) return null;

          const slDistance = Math.abs(currentPrice - slVal);
          const riskDollar = slDistance * qtyVal * contractSize;
          const balance = accountBalance || 0;
          const riskPct = balance > 0 ? (riskDollar / balance) * 100 : 0;
          const tpDollar = tpVal ? Math.abs(tpVal - currentPrice) * qtyVal * contractSize : null;
          const rrRatio = tpDollar && riskDollar > 0 ? tpDollar / riskDollar : null;

          const riskColor =
            riskPct > 5 ? "text-destructive" : riskPct > 2 ? "text-warning" : "text-buy";

          return (
            <div className="rounded-control p-2 text-[10px] space-y-1 border border-outline">
              <div className="flex items-center gap-1 mb-1">
                <AlertTriangle className={cn("icon-xs", riskColor)} />
                <span className="font-semibold text-[10px] uppercase tracking-wider text-muted-foreground">
                  Risk Analysis
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted-foreground">Risk Amount</span>
                <span className={cn("font-mono font-semibold", riskColor)}>
                  {formatCurrency(riskDollar)}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted-foreground">Risk % of Balance</span>
                <span className={cn("font-mono font-semibold", riskColor)}>
                  {riskPct.toFixed(2)}%
                </span>
              </div>
              {tpDollar != null && (
                <div className="flex justify-between">
                  <span className="text-muted-foreground">Reward</span>
                  <span className="font-mono text-buy">{formatCurrency(tpDollar)}</span>
                </div>
              )}
              {rrRatio != null && (
                <div className="flex justify-between">
                  <span className="text-muted-foreground">R:R Ratio</span>
                  <span
                    className={cn(
                      "font-mono font-semibold",
                      rrRatio >= 2 ? "text-buy" : rrRatio >= 1 ? "text-foreground" : "text-sell",
                    )}
                  >
                    1:{rrRatio.toFixed(2)}
                  </span>
                </div>
              )}
              {riskPct > 5 && (
                <div className="text-destructive text-[9px] flex items-center gap-1 mt-1">
                  <AlertTriangle className="h-2.5 w-2.5" />
                  High risk — exceeds 5% of balance
                </div>
              )}
            </div>
          );
        })()}

        {/* Margin info */}
        {symbolInfo && tick && (
          <div className="rounded-control p-2 text-[10px] space-y-1 border border-outline">
            <div className="flex justify-between">
              <span className="text-muted-foreground">Contract Size</span>
              <span>{symbolInfo.contractSize?.toLocaleString()}</span>
            </div>
            <div className="flex justify-between">
              <span className="text-muted-foreground">Margin Required</span>
              <span>
                {formatCurrency(
                  (parseFloat(quantity) || 0) *
                    (symbolInfo.contractSize ?? 0) *
                    (side === "BUY" ? tick.ask : tick.bid) *
                    ((symbolInfo.marginPercent ?? 0) / 100),
                )}
              </span>
            </div>
            <div className="flex justify-between">
              <span className="text-muted-foreground">Commission</span>
              <span>
                {formatCurrency((symbolInfo.commission ?? 0) * (parseFloat(quantity) || 0))}
              </span>
            </div>
          </div>
        )}

        {isDemo && (
          <div className="bg-amber-500/10 border border-outline rounded-control p-2 text-center">
            <p className="text-amber-400 text-[10px] font-semibold uppercase tracking-wider">
              Demo Mode
            </p>
            <p className="text-muted-foreground text-[10px] mt-0.5">
              Trading is disabled in demo mode
            </p>
          </div>
        )}
        {!isDemo && feedDown && <DisconnectedTradingBanner />}
        {disabledReason && (
          <p
            role="status"
            className="text-xs mt-1 p-1.5 rounded-control bg-warning/10 text-warning border border-outline"
          >
            {disabledReason}
          </p>
        )}
        <Button
          variant={side === "BUY" ? "buy" : "sell"}
          className="w-full"
          aria-label={
            isDemo
              ? "Demo — Trading Disabled"
              : !isFeedConnected
                ? "Disconnected — Trading Disabled"
                : isPending
                  ? "Placing…"
                  : `${side === "BUY" ? "Buy" : "Sell"} ${quantity} ${symbol}`
          }
          onClick={handleSubmit}
          loading={isPending}
          disabled={
            !effectiveAccountId || isPending || isDemo || !isFeedConnected || Boolean(disabledReason)
          }
        >
          {isDemo
            ? "Demo"
            : !isFeedConnected
              ? "Offline"
              : isPending
                ? "Placing…"
                : `${side === "BUY" ? "Buy" : "Sell"} ${quantity}`}
        </Button>

        {(submitError || placeOrder.isError) && (
          <p className="text-destructive text-xs mt-1 p-1.5 bg-destructive/10 rounded-control">
            {submitError ||
              (placeOrder.error as { message?: string } | null)?.message ||
              "Order failed"}
          </p>
        )}
        {placeOrder.isSuccess && !serverRoute && (
          <p className="text-buy text-xs mt-1 p-1.5 bg-buy/10 rounded-control">Order placed successfully</p>
        )}
      </div>
    </div>
  );
}

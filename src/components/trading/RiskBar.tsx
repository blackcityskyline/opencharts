/**
 * The risk bar over the chart (docs/ROADMAP.md → 44.5).
 *
 * One compact strip: the risk budget (`%`, `$` or fixed lots) with its step,
 * the base, the plan, the sized lots and the two arming buttons. It owns the
 * 35.2 reducer; the chart of 44.6 only feeds it pointer clicks through the
 * handle, and 44.7 sends the `ready` intent. Hidden until trading is enabled,
 * collapsible after that.
 */

import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { keyForId, registerCommand, subscribeCommands, unregisterCommand } from "../../lib/commands.ts";
import type { InstrumentSpec, RiskBase, RiskKind, SizingRisk } from "../../lib/sizing.ts";
import {
  clampRisk,
  defaultStep,
  onTradingPrefsChange,
  readTradePlans,
  readTradingPrefs,
  writeTradingPrefs,
  type TradingPrefs,
} from "../../lib/trading-prefs.ts";
import type { TradingStore } from "../../lib/trading-store.ts";
import {
  armTrade,
  cancelTrade,
  dispatchTrade,
  getTradeConfig,
  getTradeState,
  setTradeConfig,
  subscribeTradeSession,
  type TradeToolHandle,
} from "../../lib/trade-session.ts";
import type { TradeToolConfig } from "../../lib/trade-tool.ts";

export type RiskBarHandle = TradeToolHandle;

export interface RiskBarProps {
  /** Only the readable half is needed; tests pass a fake. */
  store: Pick<TradingStore, "getState" | "subscribe">;
  symbol: string;
  /** Live bid/ask mid: the entry a market order sizes from. */
  lastPrice: number | null;
  /** The selected account's contract spec, from `/api/symbols`. */
  spec: InstrumentSpec | null;
  accountCurrency?: string;
  toolRef?: (handle: RiskBarHandle | null) => void;
}

const MODE_LABEL: Record<RiskKind, string> = {
  percent: "%",
  amount: "$",
  fixedLots: "lots",
};

function riskOf(prefs: TradingPrefs): SizingRisk {
  return { kind: prefs.riskMode, value: prefs.riskValue, base: prefs.riskBase };
}

export function RiskBar({
  store,
  symbol,
  lastPrice,
  spec,
  accountCurrency = "USD",
  toolRef,
}: RiskBarProps) {
  const state = useSyncExternalStore(store.subscribe, store.getState, store.getState);
  const [prefs, setPrefs] = useState<TradingPrefs>(readTradingPrefs);
  const [plans] = useState<Record<string, unknown>>(readTradePlans);

  useEffect(() => onTradingPrefsChange(() => setPrefs(readTradingPrefs())), []);

  const account = state.selected[0] ?? null;
  const balance = account ? (state.balances[account]?.balance ?? 0) : 0;
  const equity = account ? (state.balances[account]?.equity ?? balance) : balance;
  const risk = riskOf(prefs);
  const plan = prefs.plan && plans[prefs.plan] ? (plans[prefs.plan] as TradeToolConfig["plan"]) : undefined;

  const config = useMemo<TradeToolConfig | null>(
    () =>
      spec && lastPrice != null && account
        ? {
            lastPrice,
            spec,
            balance,
            equity,
            accountCurrency,
            plan,
          }
        : null,
    [spec, lastPrice, account, balance, equity, accountCurrency, plan],
  );

  const tool = useSyncExternalStore(subscribeTradeSession, getTradeState, getTradeState);
  const dispatch = (event: Parameters<typeof dispatchTrade>[0]) => {
    dispatchTrade(event);
  };

  useEffect(() => {
    setTradeConfig(config);
  }, [config]);

  // The stored budget wins over whatever a previous mount left in the session.
  useEffect(() => {
    dispatchTrade({ type: "setRisk", risk: riskOf(prefs) });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefs.riskMode, prefs.riskValue, prefs.riskBase]);

  // The hint on a button is the command's current binding, remaps included.
  const marketKey = useSyncExternalStore(subscribeCommands, () => keyForId("trade.market") ?? "");
  const limitKey = useSyncExternalStore(subscribeCommands, () => keyForId("trade.limit") ?? "");

  // The command callbacks live outside React's render pass and read the
  // current session, so one registration serves every render.
  useEffect(() => {
    if (!toolRef) return;
    toolRef({ dispatch: dispatchTrade });
    return () => toolRef(null);
  }, [toolRef]);

  useEffect(() => {
    registerCommand({
      id: "trade.market",
      title: "Trade: market entry",
      defaultKey: "w",
      enabled: () => readTradingPrefs().enabled && getTradeConfig() != null,
      run: () => armTrade("market"),
    });
    registerCommand({
      id: "trade.limit",
      title: "Trade: limit entry",
      defaultKey: "q",
      enabled: () => readTradingPrefs().enabled && getTradeConfig() != null,
      run: () => armTrade("limit"),
    });
    registerCommand({
      id: "trade.cancel",
      title: "Trade: cancel the staged entry",
      defaultKey: "escape",
      enabled: () => getTradeState().phase !== "idle",
      run: () => cancelTrade(),
    });
    registerCommand({
      id: "trade.bar",
      title: "Trade: show or hide the risk bar",
      run: () => {
        const current = readTradingPrefs();
        writeTradingPrefs({ enabled: !current.enabled, collapsed: false });
      },
    });
    return () => {
      unregisterCommand("trade.market");
      unregisterCommand("trade.limit");
      unregisterCommand("trade.cancel");
      unregisterCommand("trade.bar");
      setTradeConfig(null);
    };
  }, []);

  if (!prefs.enabled) return null;

  if (prefs.collapsed) {
    return (
      <button
        type="button"
        className="pointer-events-auto rounded-control border border-outline bg-card px-2 py-1 text-[11px] text-muted-foreground hover:text-foreground"
        onClick={() => writeTradingPrefs({ collapsed: false })}
      >
        Trade
      </button>
    );
  }

  const update = (patch: Partial<TradingPrefs>) => {
    const next = writeTradingPrefs(patch);
    setPrefs(next);
  };

  const setRisk = (patch: Partial<SizingRisk>) => {
    const next = { ...risk, ...patch };
    update({
      riskMode: next.kind,
      riskValue: next.value,
      riskBase: next.base,
      step: next.kind === prefs.riskMode ? prefs.step : defaultStep(next.kind),
    });
    dispatch({ type: "setRisk", risk: next });
  };

  const stepBy = (direction: 1 | -1) => {
    const value = clampRisk(prefs.riskValue + direction * prefs.step, prefs.riskMode);
    setRisk({ value });
  };

  const lots = tool.preview.lots;
  const error = tool.error ?? tool.preview.error;

  return (
    <div
      role="toolbar"
      aria-label="Risk"
      data-symbol={symbol}
      className="pointer-events-auto flex items-center gap-2 rounded-control border border-outline bg-card/95 px-2 py-1 text-[11px] text-foreground shadow"
    >
      <span className="text-muted-foreground">Risk</span>
      <select
        aria-label="Risk mode"
        value={prefs.riskMode}
        onChange={(event) => {
          const kind = event.target.value as RiskKind;
          setRisk({ kind, value: kind === "percent" ? 1 : kind === "amount" ? 100 : 0.1 });
        }}
        className="bg-transparent text-[11px]"
      >
        {(["percent", "amount", "fixedLots"] as RiskKind[]).map((kind) => (
          <option key={kind} value={kind}>
            {MODE_LABEL[kind]}
          </option>
        ))}
      </select>
      <button
        type="button"
        aria-label="Decrease risk"
        className="px-1 hover:text-primary"
        onClick={() => stepBy(-1)}
      >
        −
      </button>
      <input
        aria-label="Risk value"
        type="number"
        step={prefs.step}
        min={0}
        value={prefs.riskValue}
        onChange={(event) => {
          const value = Number(event.target.value);
          if (Number.isFinite(value)) setRisk({ value: clampRisk(value, prefs.riskMode) });
        }}
        className="w-14 bg-transparent text-right tabular-nums"
      />
      <button
        type="button"
        aria-label="Increase risk"
        className="px-1 hover:text-primary"
        onClick={() => stepBy(1)}
      >
        +
      </button>

      {prefs.riskMode === "percent" && (
        <select
          aria-label="Risk base"
          value={prefs.riskBase}
          onChange={(event) => setRisk({ base: event.target.value as RiskBase })}
          className="bg-transparent text-[11px]"
        >
          <option value="balance">balance</option>
          <option value="equity">equity</option>
        </select>
      )}

      <select
        aria-label="Plan"
        value={prefs.plan}
        onChange={(event) => update({ plan: event.target.value })}
        className="bg-transparent text-[11px]"
      >
        <option value="">No plan</option>
        {Object.keys(plans).map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>

      <span aria-label="Sized lots" className="tabular-nums">
        {lots == null ? "—" : `${lots.toFixed(2)} lots`}
      </span>
      {error && <span className="text-destructive">{error}</span>}

      <button
        type="button"
        className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
        onClick={() => dispatch({ type: "arm", kind: "market" })}
      >
        Market{marketKey && (
          <span aria-hidden className="ml-1 text-muted-foreground">
            {marketKey.toUpperCase()}
          </span>
        )}
      </button>
      <button
        type="button"
        className="rounded-control border border-outline px-2 py-0.5 hover:border-outline"
        onClick={() => dispatch({ type: "arm", kind: "limit" })}
      >
        Limit{limitKey && (
          <span aria-hidden className="ml-1 text-muted-foreground">
            {limitKey.toUpperCase()}
          </span>
        )}
      </button>
      <button
        type="button"
        aria-label="Hide the risk bar"
        className="px-1 text-muted-foreground hover:text-foreground"
        onClick={() => writeTradingPrefs({ collapsed: true })}
      >
        ×
      </button>
    </div>
  );
}

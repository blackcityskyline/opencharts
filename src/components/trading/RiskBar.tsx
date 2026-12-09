/**
 * The risk bar over the chart (docs/ROADMAP.md → 44.5).
 *
 * One compact strip: the risk budget (`%`, `$` or fixed lots) with its step,
 * the base, the plan, the sized lots and the two arming buttons. It owns the
 * 35.2 reducer; the chart of 44.6 only feeds it pointer clicks through the
 * handle, and 44.7 sends the `ready` intent. Hidden until trading is enabled,
 * collapsible after that.
 */

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import type { InstrumentSpec, RiskBase, RiskKind, SizingRisk } from "../../lib/sizing.ts";
import {
  defaultStep,
  onTradingPrefsChange,
  readTradePlans,
  readTradingPrefs,
  writeTradingPrefs,
  type TradingPrefs,
} from "../../lib/trading-prefs.ts";
import type { TradingStore } from "../../lib/trading-store.ts";
import {
  initialTradeToolState,
  reduceTradeTool,
  type TradeToolConfig,
  type TradeToolEvent,
  type TradeToolState,
} from "../../lib/trade-tool.ts";

export interface RiskBarHandle {
  /** The chart's pointer click/price events go here. */
  dispatch: (event: TradeToolEvent) => void;
}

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

function clamp(value: number, mode: RiskKind): number {
  const floor = mode === "fixedLots" ? 0.01 : 0;
  return Math.max(floor, Math.round(value * 1e6) / 1e6);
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

  const [tool, setTool] = useState<TradeToolState>(() => initialTradeToolState(risk));
  const configRef = useRef(config);
  const toolStateRef = useRef(tool);
  const enabledRef = useRef(prefs.enabled);
  // Refs feed the command callbacks, which outlive a render; written in effects
  // so the render pass never touches them (React Compiler rule).
  useEffect(() => {
    configRef.current = config;
  }, [config]);
  useEffect(() => {
    toolStateRef.current = tool;
  }, [tool]);
  useEffect(() => {
    enabledRef.current = prefs.enabled;
  }, [prefs.enabled]);

  const [dispatch] = useState(
    () => (event: TradeToolEvent) =>
      setTool((previous) => {
        const current = configRef.current;
        if (!current) return previous;
        return reduceTradeTool(previous, event, current);
      }),
  );

  useEffect(() => {
    if (!toolRef) return;
    toolRef({ dispatch });
    return () => toolRef(null);
  }, [toolRef, dispatch]);

  useEffect(() => {
    const arm = (kind: "market" | "limit") => dispatch({ type: "arm", kind });
    registerCommand({
      id: "trade.market",
      title: "Trade: market entry",
      defaultKey: "w",
      enabled: () => enabledRef.current && configRef.current != null,
      run: () => arm("market"),
    });
    registerCommand({
      id: "trade.limit",
      title: "Trade: limit entry",
      defaultKey: "q",
      enabled: () => enabledRef.current && configRef.current != null,
      run: () => arm("limit"),
    });
    registerCommand({
      id: "trade.cancel",
      title: "Trade: cancel the staged entry",
      defaultKey: "escape",
      enabled: () => toolStateRef.current.phase !== "idle",
      run: () => dispatch({ type: "escape" }),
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
    };
  }, [dispatch]);

  if (!prefs.enabled) return null;

  if (prefs.collapsed) {
    return (
      <button
        type="button"
        className="pointer-events-auto rounded border border-border bg-card px-2 py-1 text-[11px] text-muted-foreground hover:text-foreground"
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
    const value = clamp(prefs.riskValue + direction * prefs.step, prefs.riskMode);
    setRisk({ value });
  };

  const lots = tool.preview.lots;
  const error = tool.error ?? tool.preview.error;

  return (
    <div
      role="toolbar"
      aria-label="Risk"
      data-symbol={symbol}
      className="pointer-events-auto flex items-center gap-2 rounded border border-border bg-card/95 px-2 py-1 text-[11px] text-foreground shadow"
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
          if (Number.isFinite(value)) setRisk({ value: clamp(value, prefs.riskMode) });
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
        className="rounded border border-border px-2 py-0.5 hover:border-primary"
        onClick={() => dispatch({ type: "arm", kind: "market" })}
      >
        Market
      </button>
      <button
        type="button"
        className="rounded border border-border px-2 py-0.5 hover:border-primary"
        onClick={() => dispatch({ type: "arm", kind: "limit" })}
      >
        Limit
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

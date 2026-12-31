/**
 * Positions and working orders across the selected accounts
 * (docs/ROADMAP.md → 44.8).
 *
 * Rows come from the trading store (44.4), actions go to the trading routes,
 * and `Close all` shows exactly what it will close before it does. Open P&L
 * and R need a live price and the symbol's spec; without them the cells stay
 * blank rather than inventing a number.
 */

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import {
  cancelOrder,
  closePosition,
  dayStartBalances,
  moveToBreakEven,
} from "../../lib/position-actions.ts";
import { readTradingPrefs } from "../../lib/trading-prefs.ts";
import {
  tradingStore,
  type ManagedTrade,
  type TradingState,
  type TradingStore,
} from "../../lib/trading-store.ts";
import { nextPlannedAction } from "../../lib/trade-plans.ts";
import { toast } from "../../services/toast.ts";
import { useTradingStore } from "../../services/store.tsx";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";

interface PriceSpec {
  tickSize: number;
  tickValue: number;
}

interface PositionsPanelProps {
  store?: Pick<TradingStore, "getState" | "subscribe" | "resync">;
  /** Live price per symbol, for the open P&L column. */
  prices?: Record<string, number>;
  /** Contract specs by symbol, for P&L and R. */
  specs?: Record<string, PriceSpec>;
  symbol?: string;
  onSelectSymbol?: (symbol: string) => void;
}

interface PanelRow {
  key: string;
  kind: "position" | "order";
  account: string;
  label: string;
  group: string;
  symbol: string;
  side: string;
  lots: number;
  entry: number | null;
  stop: number | null;
  take: number | null;
  /** Set when the 35.4 manager runs this position. */
  managed?: ManagedTrade;
}

function rowsOf(state: TradingState): PanelRow[] {
  const rows: PanelRow[] = [];
  for (const account of state.selected) {
    const meta = state.accounts.find((row) => row.id === account);
    const managed = state.managed[account] ?? [];
    for (const position of state.positions[account] ?? []) {
      rows.push({
        key: `position:${account}:${position.id}`,
        kind: "position",
        account,
        label: meta?.label ?? account,
        group: meta?.groupName ?? "",
        symbol: position.symbol,
        side: position.side,
        lots: position.lots,
        entry: position.entry,
        stop: position.stop,
        take: position.take,
        ...(() => {
          const trade = managed.find((row) => row.positionId === position.id);
          return trade ? { managed: trade } : {};
        })(),
      });
    }
    for (const order of state.orders[account] ?? []) {
      rows.push({
        key: `order:${account}:${order.id}`,
        kind: "order",
        account,
        label: meta?.label ?? account,
        group: meta?.groupName ?? "",
        symbol: order.symbol,
        side: order.side,
        lots: order.lots,
        entry: order.price,
        stop: order.stop,
        take: order.take,
      });
    }
  }
  return rows;
}

function pnlOf(row: PanelRow, price: number | undefined, spec: PriceSpec | undefined): number | null {
  if (row.kind !== "position" || price == null || !spec || row.entry == null) return null;
  const ticks = (price - row.entry) / spec.tickSize;
  const direction = row.side === "sell" ? -1 : 1;
  return ticks * direction * spec.tickValue * row.lots;
}

function rOf(row: PanelRow, price: number | undefined, spec: PriceSpec | undefined): number | null {
  if (!spec || row.entry == null || row.stop == null) return null;
  const risk = Math.abs(row.entry - row.stop) / spec.tickSize * spec.tickValue * row.lots;
  const pnl = pnlOf(row, price, spec);
  if (pnl == null || risk === 0) return null;
  return pnl / risk;
}

const money = (value: number | null) =>
  value == null ? "—" : `${value >= 0 ? "+" : ""}$${value.toFixed(2)}`;

// 51.9: a `ui_command` was gated for one account; the panel may have a row
// from another account selected, and that must never be the one acted on.
function requireAccount(params: Record<string, unknown> | undefined, account: string): void {
  const wanted = params?.accountId;
  if (typeof wanted === "string" && wanted !== account) {
    throw {
      code: "account_mismatch",
      message: `the command was gated for ${wanted}, not ${account}`,
    };
  }
}

export function PositionsPanel({
  store = tradingStore,
  prices = {},
  specs = {},
  symbol = "",
  onSelectSymbol,
}: PositionsPanelProps) {
  const state = useSyncExternalStore(store.subscribe, store.getState, store.getState);
  const [scope, setScope] = useState("all");
  const [selected, setSelected] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<PanelRow[] | null>(null);

  const rows = useMemo(() => rowsOf(state), [state]);
  const groups = useMemo(
    () => [...new Set(state.selected.map((id) => state.accounts.find((row) => row.id === id)?.groupName ?? ""))].filter(Boolean),
    [state],
  );
  const visible = useMemo(() => {
    if (scope.startsWith("group:")) {
      const group = scope.slice("group:".length);
      return rows.filter((row) => row.group === group);
    }
    if (scope.startsWith("account:")) {
      const account = scope.slice("account:".length);
      return rows.filter((row) => row.account === account);
    }
    if (scope.startsWith("symbol:")) {
      const wanted = scope.slice("symbol:".length);
      return rows.filter((row) => row.symbol === wanted);
    }
    return rows;
  }, [rows, scope]);

  const balances = state.selected.map((id) => state.balances[id]).filter((balance) => balance != null);
  const balance = balances.reduce((sum, row) => sum + row.balance, 0);
  const equity = balances.reduce((sum, row) => sum + row.equity, 0);
  const days = dayStartBalances(
    Object.fromEntries(state.selected.map((id) => [id, state.balances[id]?.balance ?? 0])),
  );
  const dayStart = state.selected.reduce((sum, id) => sum + (days[id] ?? 0), 0);
  const dayPnl = balances.length ? equity - dayStart : null;
  const accountErrors =
    (state as TradingState & { accountErrors?: Record<string, string> }).accountErrors ?? {};
  const noAccount = state.accounts.length === 0 || state.selected.length === 0;
  let blockReason: string | null = null;
  if (!noAccount) {
    for (const id of state.selected) {
      const meta = state.accounts.find((row) => row.id === id);
      if (!meta) continue;
      if (meta.tradingEnabled === false) {
        blockReason = meta.statusReason || `Trading is off for ${meta.label || id}`;
        break;
      }
      if (meta.status && meta.status !== "connected") {
        blockReason = meta.statusReason || `Account is ${meta.status}`;
        break;
      }
      if (accountErrors[id]) {
        blockReason = accountErrors[id]!;
        break;
      }
    }
  }

  // Commands read the latest rows through refs; the render pass never writes
  // them (React Compiler rule).
  const rowsRef = useRef(visible);
  useEffect(() => {
    rowsRef.current = visible;
  }, [visible]);
  const selectedRef = useRef(selected);
  useEffect(() => {
    selectedRef.current = selected;
  }, [selected]);

  const act = async (action: () => Promise<void>, title: string) => {
    if (useTradingStore.getState().isReplaying) {
      toast.info("Replay", "Replay uses the paper positions; live actions are disabled");
      return;
    }
    try {
      await action();
      await store.resync();
    } catch (error) {
      toast.error(title, error instanceof Error ? error.message : String(error));
    }
  };

  const closeRow = (row: PanelRow, half = false) => {
    const partial = half ? (readTradingPrefs().partialPct / 100) * row.lots : null;
    return act(
      () =>
        row.kind === "position"
          ? closePosition(row.account, row.key.split(":")[2]!, partial)
          : cancelOrder(row.account, row.key.split(":")[2]!),
      half ? "Close partial" : "Close",
    );
  };

  const breakEven = (row: PanelRow) =>
    act(
      () => moveToBreakEven(row.account, row.key.split(":")[2]!, row.entry ?? 0),
      "Break-even",
    );

  const closeAll = (list: PanelRow[]) => {
    for (const row of list) void closeRow(row);
    setConfirming(null);
  };

  useEffect(() => {
    const row = () => rowsRef.current.find((candidate) => candidate.key === selectedRef.current) ?? null;
    registerCommand({
      id: "trade.close",
      title: "Positions: close the selected row",
      enabled: () => row()?.kind === "position",
      run: (params) => {
        const found = row();
        if (!found) return;
        requireAccount(params, found.account);
        void closeRow(found);
      },
    });
    registerCommand({
      id: "trade.closeHalf",
      title: "Positions: close half the selected position",
      enabled: () => row()?.kind === "position",
      run: (params) => {
        const found = row();
        if (!found) return;
        requireAccount(params, found.account);
        void closeRow(found, true);
      },
    });
    registerCommand({
      id: "trade.breakeven",
      title: "Positions: move the selected stop to break-even",
      enabled: () => {
        const found = row();
        return found != null && found.entry != null;
      },
      run: (params) => {
        const found = row();
        if (!found) return;
        requireAccount(params, found.account);
        void breakEven(found);
      },
    });
    registerCommand({
      id: "trade.cancelOrder",
      title: "Positions: cancel the selected working order",
      enabled: () => row()?.kind === "order",
      run: (params) => {
        const found = row();
        if (!found) return;
        requireAccount(params, found.account);
        void closeRow(found);
      },
    });
    registerCommand({
      id: "trade.closeAll",
      title: "Positions: close everything in scope",
      run: (params) => {
        const wanted = params?.accountId;
        const list =
          typeof wanted === "string"
            ? rowsRef.current.filter((row) => row.account === wanted)
            : rowsRef.current;
        if (typeof wanted === "string" && list.length === 0) {
          throw { code: "not_found", message: `nothing to close on ${wanted}` };
        }
        setConfirming(list);
      },
    });
    return () => {
      for (const id of ["trade.close", "trade.closeHalf", "trade.breakeven", "trade.cancelOrder", "trade.closeAll"]) {
        unregisterCommand(id);
      }
    };
    // The helpers read refs, so one registration covers every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className="flex h-full flex-col overflow-hidden text-[12px] text-foreground" aria-label="Positions">
      <div className="flex items-center gap-2 border-b border-border px-2 py-1">
        <span className="text-muted-foreground">Positions</span>
        <select
          aria-label="Close all scope"
          value={scope}
          onChange={(event) => setScope(event.target.value)}
          className="ml-auto bg-transparent text-[11px]"
        >
          <option value="all">All selected</option>
          {state.selected.map((id) => (
            <option key={id} value={`account:${id}`}>
              {state.accounts.find((row) => row.id === id)?.label ?? id}
            </option>
          ))}
          {groups.map((group) => (
            <option key={group} value={`group:${group}`}>
              Group {group}
            </option>
          ))}
          {symbol && <option value={`symbol:${symbol}`}>Symbol {symbol}</option>}
        </select>
        <button
          type="button"
          className="rounded border border-border px-2 py-0.5 text-[11px] hover:border-primary"
          onClick={() => setConfirming(visible)}
        >
          Close all
        </button>
      </div>

      <div className="flex gap-3 border-b border-border px-2 py-1 text-[11px] text-muted-foreground">
        <span>Balance ${balance.toFixed(2)}</span>
        <span>Equity ${equity.toFixed(2)}</span>
        <span>Day {money(dayPnl)}</span>
      </div>

      <div className="flex-1 overflow-auto">
        <table className="w-full border-collapse text-left">
          <thead className="sticky top-0 bg-card text-[10px] text-muted-foreground">
            <tr>
              <th className="px-1 py-1 font-normal">Account</th>
              <th className="px-1 py-1 font-normal">Symbol</th>
              <th className="px-1 py-1 font-normal">Side</th>
              <th className="px-1 py-1 text-right font-normal">Lots</th>
              <th className="px-1 py-1 text-right font-normal">Entry</th>
              <th className="px-1 py-1 text-right font-normal">Stop</th>
              <th className="px-1 py-1 text-right font-normal">Take</th>
              <th className="px-1 py-1 text-right font-normal">P&amp;L</th>
              <th className="px-1 py-1 text-right font-normal">R</th>
              <th className="px-1 py-1" />
            </tr>
          </thead>
          <tbody>
            {visible.map((row) => {
              const price = prices[row.symbol];
              const spec = specs[row.symbol];
              return (
                <tr
                  key={row.key}
                  aria-selected={selected === row.key}
                  className="group border-t border-border/50 hover:bg-secondary/40 focus-within:bg-secondary/40"
                  data-kind={row.kind}
                  onClick={() => {
                    setSelected(row.key);
                    onSelectSymbol?.(row.symbol);
                  }}
                >
                  <td className="px-1 py-1">{row.label}</td>
                  <td className="px-1 py-1">
                    {row.symbol}
                    {row.managed?.plan && (
                      <div className="text-[10px] text-primary" aria-label={`Managed ${row.symbol}`}>
                        M · {nextPlannedAction(row.managed.plan, {
                          side: row.managed.side === "sell" ? "short" : "long",
                          entry: row.managed.entry,
                          stop: row.managed.stop,
                          price: price ?? row.managed.entry,
                        }) ?? "closing"}
                      </div>
                    )}
                  </td>
                  <td className="px-1 py-1">{row.side}</td>
                  <td className="px-1 py-1 text-right tabular-nums">{row.lots.toFixed(2)}</td>
                  <td className="px-1 py-1 text-right tabular-nums">{row.entry?.toFixed(5) ?? "—"}</td>
                  <td className="px-1 py-1 text-right tabular-nums">{row.stop?.toFixed(5) ?? "—"}</td>
                  <td className="px-1 py-1 text-right tabular-nums">{row.take?.toFixed(5) ?? "—"}</td>
                  <td className="px-1 py-1 text-right tabular-nums">{money(pnlOf(row, price, spec))}</td>
                  <td className="px-1 py-1 text-right tabular-nums">
                    {rOf(row, price, spec)?.toFixed(2) ?? "—"}
                  </td>
                  <td className="px-1 py-1">
                    <div className="flex justify-end gap-1 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100">
                      {row.kind === "position" ? (
                        <>
                          <button type="button" aria-label={`Close ${row.symbol}`} onClick={() => void closeRow(row)}>
                            ✕
                          </button>
                          <button
                            type="button"
                            aria-label={`Close ${row.symbol} half`}
                            onClick={() => void closeRow(row, true)}
                          >
                            ½
                          </button>
                          <button type="button" aria-label={`Break-even ${row.symbol}`} onClick={() => void breakEven(row)}>
                            BE
                          </button>
                        </>
                      ) : (
                        <button type="button" aria-label={`Cancel ${row.symbol}`} onClick={() => void closeRow(row)}>
                          ✕
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              );
            })}
            {visible.length === 0 && (
              <tr>
                <td colSpan={10} className="px-2 py-2 text-[11px] text-muted-foreground">
                  {noAccount ? (
                    <span className="flex items-center gap-2">
                      no trading account
                      <button
                        type="button"
                        className="rounded border border-border px-2 py-0.5 text-[11px] text-foreground hover:border-primary"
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
                    </span>
                  ) : blockReason ? (
                    <span role="status">{blockReason}</span>
                  ) : (
                    "No open positions or working orders."
                  )}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>

      {confirming && (
        <div className="fixed inset-0 z-[70] flex items-center justify-center bg-black/40">
          <div role="dialog" aria-label="Close all" className="w-[420px] max-w-[94vw] rounded border border-border bg-card p-3">
            <h2 className="mb-2 text-sm">Close {confirming.length} rows?</h2>
            <ul className="max-h-[40vh] overflow-auto text-[11px]">
              {confirming.map((row) => (
                <li key={row.key} className="flex justify-between border-t border-border py-1">
                  <span>
                    {row.label} · {row.symbol} · {row.side}
                  </span>
                  <span className="tabular-nums">{row.lots.toFixed(2)} lots</span>
                </li>
              ))}
            </ul>
            <div className="mt-3 flex justify-end gap-2">
              <button type="button" className="rounded border border-border px-3 py-1" onClick={() => setConfirming(null)}>
                Cancel
              </button>
              <button
                type="button"
                className="rounded border border-primary bg-primary/10 px-3 py-1"
                onClick={() => closeAll(confirming)}
              >
                Close all
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

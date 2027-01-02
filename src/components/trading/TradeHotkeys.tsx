/**
 * Trade management hotkeys (docs/ROADMAP.md → 61.4).
 *
 * `trade.market` (W) and `trade.limit` (Q) live on the risk bar because they
 * arm it; these eight act on what is open, so they live with the store. Every
 * one is a normal command: remappable, listed in the palette, refused when the
 * list it would act on is empty. On a paper account they run at once; on a real
 * one `flatten` and `reverse` wait for one Enter press that expires in 3 s.
 */

import { useEffect, useRef, useSyncExternalStore } from "react";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import { closePosition, moveToBreakEven, cancelOrder } from "../../lib/position-actions.ts";
import { clientId, trackUnprotected } from "../../lib/trade-actions.ts";
import {
  cancelTradeConfirm,
  confirmTrade,
  getTradeConfirm,
  requestTradeConfirm,
  subscribeTradeConfirm,
} from "../../lib/trade-confirm.ts";
import { dispatchTrade } from "../../lib/trade-session.ts";
import { sendLeg, type SizedLeg } from "../../lib/trade-send.ts";
import { uid } from "../../lib/uid.ts";
import { clampRisk, readTradingPrefs, writeTradingPrefs } from "../../lib/trading-prefs.ts";
import { tradingStore, type TradingPosition, type TradingStore } from "../../lib/trading-store.ts";
import { toast } from "../../services/toast.ts";
import { api } from "../../services/api.ts";
import { useTradingStore } from "../../services/store.tsx";

/** The readable half of the store; tests pass a fake. */
export type HotkeyStore = Pick<TradingStore, "getState" | "subscribe"> & {
  resync?: () => Promise<void>;
};

function report(title: string, error: unknown): void {
  toast.error(title, error instanceof Error ? error.message : String(error));
}

function positionsIn(store: HotkeyStore, keep: (row: TradingPosition) => boolean = () => true) {
  const state = store.getState();
  const selected = new Set(state.selected);
  return Object.entries(state.positions)
    .filter(([account]) => selected.has(account))
    .flatMap(([, rows]) => rows)
    .filter(keep);
}

export function TradeHotkeys({
  symbol,
  store = tradingStore,
}: {
  symbol: string;
  store?: HotkeyStore;
}) {
  const pending = useSyncExternalStore(subscribeTradeConfirm, getTradeConfirm, getTradeConfirm);
  const reverseAttempts = useRef(new Map<string, { sendId: string; closed: boolean }>());

  useEffect(() => {
    const onSymbol = (row: TradingPosition) => row.symbol === symbol;

    /** A real account is any selected one that is not the paper broker. */
    const isReal = () => {
      const state = store.getState();
      return state.selected.some(
        (id) => (state.accounts.find((account) => account.id === id)?.platform ?? "paper") !== "paper",
      );
    };

    const finish = () => void store.resync?.();

    const closeRows = async (rows: TradingPosition[], half: boolean, title: string) => {
      if (rows.length === 0) return;
      const pct = readTradingPrefs().partialPct;
      const share = (Number.isFinite(pct) && pct > 0 && pct <= 100 ? pct : 50) / 100;
      try {
        for (const row of rows) {
          await closePosition(row.accountId, row.id, half ? share * row.lots : null);
        }
        await finish();
      } catch (error) {
        report(title, error);
      }
    };

    /** Close and flip the same lots, with the old stop mirrored around entry. */
    const reverseRow = async (row: TradingPosition) => {
      if (row.stop == null) throw new Error(`no stop on ${row.symbol}: a reversal needs one`);
      const attemptKey = `${row.accountId}:${row.id}`;
      const attempt = reverseAttempts.current.get(attemptKey) ?? {
        sendId: uid(),
        closed: false,
      };
      reverseAttempts.current.set(attemptKey, attempt);
      const side = row.side.trim().toLowerCase();
      const long = side !== "short" && side !== "sell";
      const stop = long ? row.entry + (row.entry - row.stop) : row.entry - (row.stop - row.entry);
      const leg: SizedLeg = {
        account: row.accountId,
        label: row.accountId,
        lots: row.lots,
        riskAmount: 0,
        actualRisk: 0,
        error: null,
      };
      if (!attempt.closed) {
        await closePosition(row.accountId, row.id, null);
        attempt.closed = true;
      }
      // The same route an armed trade takes: idempotency key, guards, audit row.
      const intent = {
        side: (long ? "short" : "long") as "short" | "long",
        type: "market" as const,
        stop,
        lots: row.lots,
      };
      const result = await sendLeg(
        "",
        clientId(),
        row.symbol,
        intent,
        leg,
        fetch,
        undefined,
        attempt.sendId,
      );
      if (result?.unprotected) {
        trackUnprotected(result, row.symbol, intent);
        toast.warning(
          `Open without protection — ${result.label}`,
          `Position ${result.unprotected.positionId} is open without protection.`,
        );
      }
      if (result && !result.ok) throw new Error(result.message);
      if (result?.ok) {
        reverseAttempts.current.delete(attemptKey);
        void api
          .createJournalEntry({
            accountId: row.accountId,
            symbolName: row.symbol,
            side: long ? "SELL" : "BUY",
            entryPrice: row.entry,
            tags: ["confirm"],
            notes: "Order sent after Confirm (hotkey reverse)",
          })
          .catch(() => {
            // The reversal is already sent; the journal write is best effort.
          });
      }
    };

    const reverse = async (rows: TradingPosition[]) => {
      try {
        for (const row of rows) await reverseRow(row);
        await finish();
      } catch (error) {
        report("Reverse", error);
      }
    };

    const moveStops = async (rows: TradingPosition[]) => {
      try {
        for (const row of rows) {
          if (row.stop != null && row.stop !== row.entry) {
            await moveToBreakEven(row.accountId, row.id, row.entry);
          }
        }
        await finish();
      } catch (error) {
        report("Break-even", error);
      }
    };

    const cancelWorking = async () => {
      const state = store.getState();
      const selected = new Set(state.selected);
      const rows = Object.entries(state.orders)
        .filter(([account]) => selected.has(account))
        .flatMap(([, list]) => list)
        .filter((row) => row.symbol === symbol);
      try {
        for (const row of rows) await cancelOrder(row.accountId, row.id);
        await finish();
      } catch (error) {
        report("Cancel orders", error);
      }
    };

    /** Two steps: the typed risk value and the sizing session's copy of it. */
    const bumpRisk = (direction: 1 | -1) => {
      const prefs = readTradingPrefs();
      const value = clampRisk(prefs.riskValue + direction * prefs.step, prefs.riskMode);
      writeTradingPrefs({ riskValue: value });
      dispatchTrade({ type: "setRisk", risk: { kind: prefs.riskMode, value, base: prefs.riskBase } });
    };

    /** 61.15: on a non-paper account with preview on, a hotkey opens the preview. */
    const replaying = () => useTradingStore.getState().isReplaying;
    const previewing = () => isReal() && readTradingPrefs().confirm;
    const previewed = (label: string, run: () => void) => {
      if (replaying()) return;
      if (previewing()) requestTradeConfirm(`Preview: ${label}`, run);
      else run();
    };
    /** Flatten and reverse ask once on a real account, never on paper. */
    const guarded = (label: string, run: () => void) => {
      if (replaying()) return;
      if (previewing()) requestTradeConfirm(`Preview: ${label}`, run);
      else if (isReal()) requestTradeConfirm(label, run);
      else run();
    };

    const commands = [
      {
        id: "trade.close_all",
        title: "Trade: close the symbol",
        defaultKey: "c",
        enabled: () => readTradingPrefs().enabled && positionsIn(store, onSymbol).length > 0,
        run: () =>
          previewed("Close the symbol", () =>
            void closeRows(positionsIn(store, onSymbol), false, "Close symbol"),
          ),
      },
      {
        id: "trade.close_half",
        title: "Trade: close half the symbol",
        defaultKey: "shift+c",
        enabled: () => readTradingPrefs().enabled && positionsIn(store, onSymbol).length > 0,
        run: () =>
          previewed("Close half the symbol", () =>
            void closeRows(positionsIn(store, onSymbol), true, "Close half"),
          ),
      },
      {
        id: "trade.stop_to_break_even",
        title: "Trade: stop to break-even on the symbol",
        defaultKey: "b",
        enabled: () =>
          readTradingPrefs().enabled &&
          positionsIn(store, onSymbol).some((row) => row.stop != null && row.stop !== row.entry),
        run: () =>
          previewed("Move stops to break-even", () => void moveStops(positionsIn(store, onSymbol))),
      },
      {
        id: "trade.cancel_orders",
        title: "Trade: cancel working orders on the symbol",
        defaultKey: "x",
        enabled: () => readTradingPrefs().enabled,
        run: () =>
          previewed("Cancel working orders", () => void cancelWorking()),
      },
      {
        id: "trade.flatten",
        title: "Trade: flatten every position of the selected accounts",
        defaultKey: "shift+f",
        enabled: () => readTradingPrefs().enabled && positionsIn(store).length > 0,
        run: () =>
          guarded("Flatten every position of the selected accounts", () =>
            void closeRows(positionsIn(store), false, "Flatten"),
          ),
      },
      {
        id: "trade.reverse",
        title: "Trade: reverse the symbol",
        defaultKey: "r",
        enabled: () => readTradingPrefs().enabled && positionsIn(store, onSymbol).length > 0,
        run: () => guarded("Reverse the position on this symbol", () => void reverse(positionsIn(store, onSymbol))),
      },
      {
        id: "trade.risk_up",
        title: "Trade: one risk step up",
        defaultKey: "]",
        enabled: () => readTradingPrefs().enabled,
        run: () => bumpRisk(1),
      },
      {
        id: "trade.risk_down",
        title: "Trade: one risk step down",
        defaultKey: "[",
        enabled: () => readTradingPrefs().enabled,
        run: () => bumpRisk(-1),
      },
      {
        id: "trade.confirm",
        title: "Trade: confirm the pending flatten or reverse",
        defaultKey: "enter",
        enabled: () => getTradeConfirm() != null,
        run: () => {
          if (!replaying()) void confirmTrade();
        },
      },
    ];
    for (const command of commands) registerCommand(command);
    return () => {
      for (const command of commands) unregisterCommand(command.id);
      // A pending confirmation belongs to no symbol.
      cancelTradeConfirm();
    };
  }, [symbol, store]);

  if (!pending) return null;
  return (
    <div
      role="alertdialog"
      aria-label="Confirm the trade"
      data-testid="trade-confirm"
      className="pointer-events-auto fixed bottom-16 left-1/2 z-[70] -translate-x-1/2 rounded-control border border-outline bg-card px-3 py-2 text-xs shadow-xl"
    >
      <span className="font-medium">{pending.label}</span>
      <span className="ml-2 text-muted-foreground">Enter to confirm</span>
      <button
        type="button"
        className="ml-2 rounded-control border border-outline px-1.5 py-0.5 text-foreground hover:bg-secondary"
        onClick={() => void confirmTrade()}
      >
        Confirm
      </button>
      <button
        type="button"
        className="ml-1 rounded-control border border-outline px-1.5 py-0.5 text-muted-foreground hover:text-foreground"
        onClick={cancelTradeConfirm}
      >
        Cancel
      </button>
    </div>
  );
}

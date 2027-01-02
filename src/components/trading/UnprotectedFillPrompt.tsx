/** Actions for a market order that filled before its stop/take could be set. */

import { useSyncExternalStore } from "react";
import {
  closeUnprotected,
  getUnprotectedFills,
  protectUnprotected,
  subscribeUnprotected,
} from "../../lib/trade-actions.ts";
import { toast } from "../../services/toast.ts";

function fail(title: string, error: unknown): void {
  toast.error(title, error instanceof Error ? error.message : String(error));
}

export function UnprotectedFillPrompt() {
  const fills = useSyncExternalStore(
    subscribeUnprotected,
    getUnprotectedFills,
    getUnprotectedFills,
  );
  if (fills.length === 0) return null;

  return (
    <div
      role="alertdialog"
      aria-label="Open without protection"
      className="pointer-events-auto fixed bottom-16 left-1/2 z-[70] w-[420px] max-w-[94vw] -translate-x-1/2 rounded-control border border-outline bg-card p-3 text-[12px] text-foreground shadow-xl"
    >
      <h2 className="mb-1 text-sm font-semibold">open without protection</h2>
      <ul>
        {fills.map((fill) => (
          <li
            key={`${fill.account}:${fill.positionId}`}
            className="border-t border-outline py-2 first:border-t-0"
          >
            <div className="flex justify-between gap-2">
              <span>
                {fill.label} · {fill.symbol}
              </span>
              <span className="tabular-nums">Position {fill.positionId}</span>
            </div>
            {fill.reason && (
              <p className="mt-0.5 text-[11px] text-muted-foreground">{fill.reason}</p>
            )}
            <div className="mt-1.5 flex gap-2">
              <button
                type="button"
                className="rounded-control border border-outline bg-primary/10 px-2 py-0.5"
                onClick={() =>
                  void protectUnprotected(fill).catch((error) => fail("Set protection", error))
                }
              >
                Set protection
              </button>
              <button
                type="button"
                className="rounded-control border border-outline px-2 py-0.5"
                onClick={() =>
                  void closeUnprotected(fill).catch((error) => fail("Close", error))
                }
              >
                Close
              </button>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}

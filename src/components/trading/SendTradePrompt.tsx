/** The confirmation table before a trade is sent (docs/ROADMAP.md → 44.7). */

import { useSyncExternalStore } from "react";
import {
  cancelSend,
  confirmSend,
  getPendingSend,
  subscribeSend,
} from "../../lib/trade-actions.ts";

export function SendTradePrompt() {
  const send = useSyncExternalStore(subscribeSend, getPendingSend, getPendingSend);
  if (!send) return null;
  const { intent, legs, symbol } = send;
  const side = intent.side === "long" ? "Buy" : "Sell";

  return (
    <div className="fixed inset-0 z-[70] flex items-center justify-center bg-black/40">
      <div
        role="dialog"
        aria-label="Order preview"
        data-order-preview="chart"
        className="w-[460px] max-w-[94vw] rounded-control border border-outline bg-card p-4 text-[12px] text-foreground shadow-2xl"
      >
        <h2 className="mb-2 text-sm">
          {side} {intent.type} {symbol}
        </h2>
        <table className="w-full border-collapse text-left">
          <thead>
            <tr className="text-muted-foreground">
              <th className="py-1 font-normal">Account</th>
              <th className="py-1 text-right font-normal">Lots</th>
              <th className="py-1 text-right font-normal">Risk</th>
            </tr>
          </thead>
          <tbody>
            {legs.map((leg) => (
              <tr key={leg.account} className="border-t border-outline">
                <td className="py-1">{leg.label}</td>
                <td className="py-1 text-right tabular-nums">
                  {leg.error ? "—" : leg.lots.toFixed(2)}
                </td>
                <td className="py-1 text-right tabular-nums">
                  {leg.error ? (
                    <span className="text-destructive">{leg.error}</span>
                  ) : (
                    `$${leg.actualRisk.toFixed(2)}`
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        <div className="mt-3 flex justify-end gap-2">
          <button
            type="button"
            className="rounded-control border border-outline px-3 py-1"
            onClick={cancelSend}
          >
            Cancel
          </button>
          <button
            type="button"
            className="rounded-control border border-outline bg-primary/10 px-3 py-1"
            onClick={() => void confirmSend()}
          >
            Confirm {legs.length === 1 ? "" : `${legs.length} orders`}
          </button>
        </div>
      </div>
    </div>
  );
}

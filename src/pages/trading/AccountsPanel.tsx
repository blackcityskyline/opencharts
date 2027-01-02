/**
 * Bottom panel → Accounts (docs/ROADMAP.md → 74.4).
 *
 * One row per trading account of the signed-in user, read from
 * `/api/trading/state` (the same account/balance state the terminal reads).
 * An account that is not connected says so and shows dashes, never zeros;
 * amounts use the account's own currency. The live switch stays read-only
 * until roadmap 57.7.
 */

import { useEffect, useState } from "react";
import { Button } from "../../components/ui/button.tsx";
import { EmptyState } from "../../components/ui/empty-state.tsx";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import { tradingApi, type TradingAccountSummary } from "../../ocd/trading.ts";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";

function amount(value: number | null | undefined, currency: string | null | undefined, connected: boolean): string {
  if (!connected || value == null || !Number.isFinite(value)) return "—";
  const formatted = new Intl.NumberFormat(undefined, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  }).format(value);
  return currency ? `${formatted} ${currency}` : formatted;
}

function lastUpdate(seconds: number | null | undefined): string {
  if (!seconds) return "—";
  return new Date(seconds * 1000).toLocaleString();
}

export function AccountsPanel({ baseUrl = ocdBaseUrl() }: { baseUrl?: string }) {
  const [accounts, setAccounts] = useState<TradingAccountSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void tradingApi
      .state(baseUrl)
      .then((state) => {
        if (cancelled) return;
        setAccounts(Array.isArray(state.accounts) ? state.accounts : []);
        setError(null);
      })
      .catch(() => {
        if (cancelled) return;
        setAccounts([]);
        setError("Could not read accounts");
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl, setAccounts]);

  if (error) return <p className="p-3 text-xs text-destructive">{error}</p>;
  if (accounts === null) return <p className="p-3 text-xs text-muted-foreground">Loading accounts…</p>;
  if (accounts.length === 0) {
    return (
      <EmptyState
        sentence="No trading account."
        action={{
          label: "Open Trading accounts",
          onClick: () =>
            window.dispatchEvent(
              new CustomEvent(OPEN_CHART_SETTINGS, {
                detail: "accounts",
                cancelable: true,
              }),
            ),
        }}
      />
    );
  }

  return (
    <div className="overflow-auto p-2">
      <table className="w-full text-left text-[11px]">
        <thead className="text-muted-foreground">
          <tr className="border-b border-outline">
            {[
              "Name",
              "Company",
              "Type",
              "Login",
              "Currency",
              "Balance",
              "Equity",
              "Margin used",
              "Free margin",
              "Connected",
              "Trading",
              "Last update",
              "",
            ].map((label) => (
              <th key={label} className="whitespace-nowrap px-2 py-1 font-medium">
                {label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {accounts.map((account) => {
            const currency = account.currency ?? null;
            const connected = account.connected === true;
            return (
              <tr key={account.id} data-account-row={account.id} className="border-b border-outline">
                <td className="px-2 py-1 font-medium text-foreground">{account.label}</td>
                <td className="px-2 py-1">{account.broker || account.platform}</td>
                <td className="whitespace-nowrap px-2 py-1">
                  {account.mode}
                  {account.mode === "live" && (
                    <span className="ml-1 rounded-control border border-outline px-1 text-[10px] text-amber-500">
                      read-only
                    </span>
                  )}
                </td>
                <td className="px-2 py-1 font-mono">{account.login || "—"}</td>
                <td className="px-2 py-1">{currency || "—"}</td>
                <td className="px-2 py-1 tabular-nums">
                  {amount(account.balance, currency, connected)}
                </td>
                <td className="px-2 py-1 tabular-nums">
                  {amount(account.equity, currency, connected)}
                </td>
                <td className="px-2 py-1 tabular-nums">
                  {amount(account.marginUsed, currency, connected)}
                </td>
                <td className="px-2 py-1 tabular-nums">
                  {amount(account.freeMargin, currency, connected)}
                </td>
                <td className={`px-2 py-1 ${connected ? "text-primary" : "text-amber-500"}`}>
                  {connected ? "connected" : "not connected"}
                </td>
                <td className="px-2 py-1">
                  {account.tradingEnabled ? "trading on" : "trading off"}
                </td>
                <td className="whitespace-nowrap px-2 py-1 text-muted-foreground">
                  {lastUpdate(account.lastUpdate)}
                </td>
                <td className="px-2 py-1">
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      window.dispatchEvent(
                        new CustomEvent(OPEN_CHART_SETTINGS, {
                          detail: "accounts",
                          cancelable: true,
                        }),
                      )
                    }
                  >
                    Manage
                  </Button>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

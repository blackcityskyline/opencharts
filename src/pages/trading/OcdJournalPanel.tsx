/**
 * Bottom panel → Journal (docs/ROADMAP.md → 42.10).
 *
 * The ocd build's own journal: the server lists, groups and summarises; this
 * panel is the filter bar, the stats strip and the table. The demo build keeps
 * its device-local journal (TradeJournalPanel).
 */

import { TOKENS } from "../../styles/tokens.ts";
import { useEffect, useMemo, useState } from "react";
import { cn } from "../../lib/utils.ts";
import { EmptyState } from "../../components/ui/empty-state.tsx";
import { openOrderTicket } from "./settings-event.ts";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import {
  journalApi,
  type JournalFilters,
  type JournalStats,
  type JournalTag,
  type JournalTrade,
  type StatsResponse,
} from "../../ocd/journal.ts";
import { accountsApi, type OcdAccount } from "../../ocd/trading.ts";
import { TradeDetailDrawer } from "./TradeDetailDrawer.tsx";
import { JournalImportDialog } from "./JournalImportDialog.tsx";
import { useAuthStore } from "../../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";

const JOURNAL_VIEW_PREF = "workspace_journal_view";

function readJournalView(userId?: string | null): Record<string, unknown> {
  try {
    const raw = readTraderPrefs(userId)[JOURNAL_VIEW_PREF];
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function savedString(view: Record<string, unknown>, key: string, fallback: string): string {
  return typeof view[key] === "string" ? (view[key] as string) : fallback;
}

const GROUPINGS = ["none", "tag", "session", "weekday", "hour", "symbol", "setup", "account", "month"] as const;

function price(value: number | null): string {
  if (value == null) return "—";
  const digits = Math.abs(value) >= 100 ? 2 : Math.abs(value) >= 10 ? 3 : 5;
  return value.toFixed(digits);
}

function money(value: number | null): string {
  if (value == null) return "—";
  const sign = value < 0 ? "−" : "";
  return `${sign}$${Math.abs(value).toFixed(2)}`;
}

function percent(value: number): string {
  return `${(value * 100).toFixed(1)}%`;
}

function hold(trade: JournalTrade): string {
  if (trade.status !== "closed") return "—";
  if (trade.entryTimeUnknown || trade.closeTimeUnknown || trade.closedAt == null) return "?";
  const seconds = trade.closedAt - trade.openedAt;
  const days = Math.floor(seconds / 86_400);
  const hours = Math.floor((seconds % 86_400) / 3_600);
  const minutes = Math.floor((seconds % 3_600) / 60);
  return days > 0 ? `${days}d ${hours}h` : hours > 0 ? `${hours}h ${minutes}m` : `${minutes}m`;
}

function day(seconds: number): string {
  return new Date(seconds * 1000).toISOString().slice(0, 16).replace("T", " ");
}

function dateSeconds(value: string, endOfDay = false): number | undefined {
  if (!value) return undefined;
  const ms = Date.parse(`${value}T00:00:00Z`);
  if (!Number.isFinite(ms)) return undefined;
  return Math.floor(ms / 1000) + (endOfDay ? 86_399 : 0);
}

function Sparkline({ equity }: { equity: JournalStats["equity"] }) {
  if (equity.length < 2) return null;
  const values = equity.map((point) => point.net);
  const min = Math.min(...values, 0);
  const max = Math.max(...values, 0);
  const span = max - min || 1;
  const points = values
    .map((value, index) => {
      const x = (index / (values.length - 1)) * 100;
      const y = 28 - ((value - min) / span) * 26;
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    })
    .join(" ");
  const last = values[values.length - 1]!;
  return (
    <svg
      aria-label="Equity curve"
      viewBox="0 0 100 30"
      preserveAspectRatio="none"
      className="h-8 w-28"
    >
      <polyline
        points={points}
        fill="none"
        stroke={last >= 0 ? TOKENS.journalUp : TOKENS.journalDown}
        strokeWidth="1.5"
        vectorEffect="non-scaling-stroke"
      />
    </svg>
  );
}

function StatsStrip({ stats }: { stats: JournalStats | null }) {
  if (!stats) return null;
  return (
    <div className="flex flex-wrap items-center gap-x-5 gap-y-1 border-b border-outline px-3 py-1.5 text-[11px]">
      <span className="text-muted-foreground">
        Trades <span className="tabular-nums text-foreground">{stats.count}</span>
      </span>
      <span className="text-muted-foreground">
        Win rate <span className="tabular-nums text-foreground">{percent(stats.winRate)}</span>
      </span>
      <span className="text-muted-foreground">
        Avg R <span className="tabular-nums text-foreground">{stats.avgR.toFixed(2)}</span>
      </span>
      <span className="text-muted-foreground">
        Expectancy <span className="tabular-nums text-foreground">{money(stats.expectancy)}</span>
      </span>
      <span className="text-muted-foreground">
        Profit factor{" "}
        <span className="tabular-nums text-foreground">
          {stats.profitFactor == null ? "—" : stats.profitFactor.toFixed(2)}
        </span>
      </span>
      <span className="text-muted-foreground">
        Net{" "}
        <span className={cn("tabular-nums", stats.net >= 0 ? "text-emerald-500" : "text-red-500")}>
          {money(stats.net)}
        </span>
      </span>
      <span className="text-muted-foreground">
        Max DD <span className="tabular-nums text-foreground">{money(stats.maxDrawdown)}</span>
      </span>
      {stats.costsUnknown ? (
        <span className="text-amber-500" title="The venue did not state what these trades cost">
          Costs unknown <span className="tabular-nums">{stats.costsUnknown}</span>
        </span>
      ) : null}
      <Sparkline equity={stats.equity} />
    </div>
  );
}

const selectClass =
  "rounded-control border border-outline bg-transparent px-1.5 py-0.5 text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary";

export function OcdJournalPanel({ baseUrl = ocdBaseUrl() }: { baseUrl?: string }) {
  const userId = useAuthStore((s) => s.user?.id);
  const [accounts, setAccounts] = useState<OcdAccount[]>([]);
  const [tags, setTags] = useState<JournalTag[]>([]);
  const [trades, setTrades] = useState<JournalTrade[]>([]);
  const [total, setTotal] = useState(0);
  const [stats, setStats] = useState<StatsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [initialView] = useState(() => readJournalView(userId));
  const [account, setAccount] = useState(() =>
    savedString(initialView, "account", "all"),
  );
  const [symbol, setSymbol] = useState(() => savedString(initialView, "symbol", ""));
  const [side, setSide] = useState(() => savedString(initialView, "side", ""));
  const [result, setResult] = useState(() => savedString(initialView, "result", ""));
  const [source, setSource] = useState(() => savedString(initialView, "source", ""));
  const [setup, setSetup] = useState(() => savedString(initialView, "setup", ""));
  const [tag, setTag] = useState(() => savedString(initialView, "tag", ""));
  const [starred, setStarred] = useState(() => initialView.starred === true);
  const [from, setFrom] = useState(() => savedString(initialView, "from", ""));
  const [to, setTo] = useState(() => savedString(initialView, "to", ""));
  const [groupBy, setGroupBy] = useState<(typeof GROUPINGS)[number]>(() => {
    const saved = savedString(initialView, "groupBy", "none");
    return (GROUPINGS as readonly string[]).includes(saved)
      ? (saved as (typeof GROUPINGS)[number])
      : "none";
  });
  const [openTrade, setOpenTrade] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    const view = JSON.stringify({
      account,
      symbol,
      side,
      result,
      source,
      setup,
      tag,
      starred,
      from,
      to,
      groupBy,
    });
    const prefs = readTraderPrefs(userId);
    if (prefs[JOURNAL_VIEW_PREF] !== view) {
      writeTraderPrefs({ ...prefs, [JOURNAL_VIEW_PREF]: view }, userId);
    }
  }, [account, symbol, side, result, source, setup, tag, starred, from, to, groupBy, userId]);

  useEffect(() => {
    let cancelled = false;
    void Promise.all([
      accountsApi.list(baseUrl).catch(() => [] as OcdAccount[]),
      journalApi.tags(baseUrl).catch(() => [] as JournalTag[]),
    ]).then(([nextAccounts, nextTags]) => {
      if (cancelled) return;
      setAccounts(nextAccounts);
      setTags(nextTags);
    });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  const groups = useMemo(
    () => [...new Set(accounts.map((entry) => entry.groupName).filter(Boolean))].sort(),
    [accounts],
  );

  const filters = useMemo<JournalFilters>(() => {
    // 77.2: the Journal reads both broker and paper trades; each row names its
    // source. A selected source still narrows the list server-side.
    const next: JournalFilters = { limit: 100, includePaper: true };
    if (account.startsWith("group:")) next.group = account.slice("group:".length);
    else if (account !== "all") next.accounts = account;
    if (symbol.trim()) next.symbol = symbol.trim().toUpperCase();
    if (side) next.side = side;
    if (result) next.result = result;
    if (source) next.source = source;
    if (setup.trim()) next.setup = setup.trim();
    if (tag) next.tag = tag;
    if (starred) next.starred = true;
    const start = dateSeconds(from);
    const end = dateSeconds(to, true);
    if (start != null) next.from = start;
    if (end != null) next.to = end;
    if (groupBy !== "none") next.groupBy = groupBy;
    return next;
  }, [account, symbol, side, result, source, setup, tag, starred, from, to, groupBy]);

  useEffect(() => {
    let cancelled = false;
    void Promise.all([journalApi.list(filters, baseUrl), journalApi.stats(filters, baseUrl)])
      .then(([list, summary]) => {
        if (cancelled) return;
        setTrades(list.trades);
        setTotal(list.total);
        setStats(summary);
        setError(null);
      })
      .catch((problem: unknown) => {
        if (cancelled) return;
        setError(problem instanceof Error ? problem.message : "journal unavailable");
        setTrades([]);
        setTotal(0);
        setStats(null);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [filters, baseUrl, version]);

  const download = async (format: "obsidian" | "csv"): Promise<void> => {
    try {
      const response = await fetch(`${baseUrl}/api/journal/export`, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ format, filters }),
      });
      if (!response.ok) throw new Error(`export → ${response.status}`);
      const url = URL.createObjectURL(await response.blob());
      const link = document.createElement("a");
      link.href = url;
      link.download = `journal-${format}.zip`;
      link.click();
      URL.revokeObjectURL(url);
    } catch (problem) {
      setError(problem instanceof Error ? problem.message : "export failed");
    }
  };

  const labels = useMemo(
    () => new Map(accounts.map((entry) => [entry.id, entry.label])),
    [accounts],
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b border-outline px-3 py-1.5">
        <select
          aria-label="Account"
          value={account}
          onChange={(event) => setAccount(event.target.value)}
          className={selectClass}
        >
          <option value="all">All accounts</option>
          {groups.map((name) => (
            <option key={`group:${name}`} value={`group:${name}`}>
              Group: {name}
            </option>
          ))}
          {accounts.map((entry) => (
            <option key={entry.id} value={entry.id}>
              {entry.label}
            </option>
          ))}
        </select>

        <input
          aria-label="Symbol filter"
          placeholder="Symbol"
          value={symbol}
          onChange={(event) => setSymbol(event.target.value)}
          className="w-24 rounded-control border border-outline bg-transparent px-1.5 py-0.5 text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
        />
        <select aria-label="Side filter" value={side} onChange={(event) => setSide(event.target.value)} className={selectClass}>
          <option value="">Side</option>
          <option value="buy">Buy</option>
          <option value="sell">Sell</option>
        </select>
        <select aria-label="Result filter" value={result} onChange={(event) => setResult(event.target.value)} className={selectClass}>
          <option value="">Result</option>
          <option value="win">Win</option>
          <option value="loss">Loss</option>
          <option value="be">Break even</option>
        </select>
        <select aria-label="Source filter" value={source} onChange={(event) => setSource(event.target.value)} className={selectClass}>
          <option value="">Source</option>
          {["broker", "paper", "manual", "import", "backtest"].map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </select>
        <input
          aria-label="Setup filter"
          placeholder="Setup"
          value={setup}
          onChange={(event) => setSetup(event.target.value)}
          className="w-24 rounded-control border border-outline bg-transparent px-1.5 py-0.5 text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
        />
        <select aria-label="Tag filter" value={tag} onChange={(event) => setTag(event.target.value)} className={selectClass}>
          <option value="">Tag</option>
          {tags.map((entry) => (
            <option key={entry.id} value={entry.name}>
              {entry.name}
            </option>
          ))}
        </select>
        <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
          <input
            type="checkbox"
            aria-label="Starred only"
            checked={starred}
            onChange={(event) => setStarred(event.target.checked)}
          />
          Starred
        </label>
        <input
          type="date"
          aria-label="From date"
          value={from}
          onChange={(event) => setFrom(event.target.value)}
          className={selectClass}
        />
        <input
          type="date"
          aria-label="To date"
          value={to}
          onChange={(event) => setTo(event.target.value)}
          className={selectClass}
        />
        <div className="ml-auto flex items-center gap-1">
          <button
            type="button"
            onClick={() => setImporting(true)}
            className="rounded-control border border-outline px-2 py-0.5 text-[11px] text-foreground hover:bg-secondary"
          >
            Import CSV
          </button>
          <button
            type="button"
            onClick={() => void download("obsidian")}
            className="rounded-control border border-outline px-2 py-0.5 text-[11px] text-foreground hover:bg-secondary"
          >
            Export Obsidian
          </button>
          <button
            type="button"
            onClick={() => void download("csv")}
            className="rounded-control border border-outline px-2 py-0.5 text-[11px] text-foreground hover:bg-secondary"
          >
            Export CSV
          </button>
        </div>
        <select
          aria-label="Group by"
          value={groupBy}
          onChange={(event) => setGroupBy(event.target.value as (typeof GROUPINGS)[number])}
          className={selectClass}
        >
          {GROUPINGS.map((name) => (
            <option key={name} value={name}>
              {name === "none" ? "No grouping" : `Group: ${name}`}
            </option>
          ))}
        </select>
      </div>

      <StatsStrip stats={stats?.stats ?? null} />

      {stats?.groups && stats.groups.length > 0 && (
        <div className="flex flex-wrap gap-3 border-b border-outline px-3 py-1 text-[10px] text-muted-foreground">
          {stats.groups.map((group) => (
            <span key={group.key}>
              {group.key}: <span className="tabular-nums text-foreground">{group.stats.count}</span> ·{" "}
              <span className="tabular-nums text-foreground">{money(group.stats.net)}</span>
            </span>
          ))}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto">
        {loading ? (
          <p className="px-3 py-4 text-xs text-muted-foreground">Loading journal…</p>
        ) : error ? (
          <p role="alert" className="px-3 py-4 text-xs text-destructive">
            {error}
          </p>
        ) : trades.length === 0 ? (
          <EmptyState
            sentence="No trades match these filters."
            action={{ label: "Open order ticket", onClick: openOrderTicket }}
          />
        ) : (
          <table className="w-full text-[11px]">
            <thead className="sticky top-0 bg-card text-muted-foreground">
              <tr className="text-left">
                <th className="py-1 pl-3 pr-2 font-medium">Time</th>
                <th className="py-1 pr-2 font-medium">Hold</th>
                <th className="py-1 pr-2 font-medium">Account</th>
                <th className="py-1 pr-2 font-medium">Source</th>
                <th className="py-1 pr-2 font-medium">Symbol</th>
                <th className="py-1 pr-2 font-medium">Side</th>
                <th className="py-1 pr-2 text-right font-medium">Lots</th>
                <th className="py-1 pr-2 text-right font-medium">Entry</th>
                <th className="py-1 pr-2 text-right font-medium">Exit</th>
                <th className="py-1 pr-2 text-right font-medium">Net</th>
                <th className="py-1 pr-2 text-right font-medium">R</th>
                <th className="py-1 pr-2 font-medium">Tags</th>
                <th className="py-1 pr-2 font-medium">Setup</th>
                <th className="py-1 pr-3 font-medium">Rating</th>
              </tr>
            </thead>
            <tbody>
              {trades.map((trade) => (
                <tr
                  key={trade.id}
                  tabIndex={0}
                  onClick={() => setOpenTrade(trade.id)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" || event.key === " ") {
                      event.preventDefault();
                      setOpenTrade(trade.id);
                    }
                  }}
                  className="cursor-pointer border-t border-outline hover:bg-secondary/40 focus-visible:bg-secondary/60 focus-visible:outline-none"
                >
                  <td className="py-0.5 pl-3 pr-2 tabular-nums">
                    {trade.entryTimeUnknown ? "?" : day(trade.openedAt)}
                  </td>
                  <td className="py-0.5 pr-2 tabular-nums">{hold(trade)}</td>
                  <td className="py-0.5 pr-2">{labels.get(trade.accountId ?? "") ?? "—"}</td>
                  <td className="py-0.5 pr-2">{trade.source}</td>
                  <td className="py-0.5 pr-2">{trade.symbol}</td>
                  <td className={cn("py-0.5 pr-2 capitalize", trade.side === "buy" ? "text-emerald-500" : "text-red-500")}>
                    {trade.side}
                  </td>
                  <td className="py-0.5 pr-2 text-right tabular-nums">{trade.lotsTotal.toFixed(2)}</td>
                  <td className="py-0.5 pr-2 text-right tabular-nums">{price(trade.entryAvg)}</td>
                  <td className="py-0.5 pr-2 text-right tabular-nums">{price(trade.exitAvg)}</td>
                  <td
                    className={cn(
                      "py-0.5 pr-2 text-right tabular-nums",
                      trade.net >= 0 ? "text-emerald-500" : "text-red-500",
                    )}
                  >
                    {money(trade.net)}
                  </td>
                  <td className="py-0.5 pr-2 text-right tabular-nums">
                    {trade.rMultiple == null ? "—" : trade.rMultiple.toFixed(2)}
                  </td>
                  <td className="py-0.5 pr-2">
                    <span className="flex flex-wrap gap-1">
                      {trade.tags.map((entry) => (
                        <span
                          key={entry.id}
                          className="rounded-control bg-secondary px-1 text-[10px] text-secondary-foreground"
                          style={entry.color ? { color: entry.color } : undefined}
                        >
                          {entry.name}
                        </span>
                      ))}
                    </span>
                  </td>
                  <td className="py-0.5 pr-2">{trade.setup ?? "—"}</td>
                  <td className="py-0.5 pr-3 text-amber-500">
                    {trade.rating == null ? "—" : "★".repeat(Math.max(0, Math.min(5, trade.rating)))}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      <div className="border-t border-outline px-3 py-1 text-[10px] text-muted-foreground">
        {total} trade{total === 1 ? "" : "s"}
        {total > trades.length ? ` · showing ${trades.length}` : ""}
      </div>
      {importing && (
        <JournalImportDialog
          baseUrl={baseUrl}
          accountId={account === "all" || account.startsWith("group:") ? undefined : account}
          onClose={() => setImporting(false)}
          onImported={() => setVersion((value) => value + 1)}
        />
      )}
      <TradeDetailDrawer
        key={openTrade ?? "none"}
        tradeId={openTrade}
        onClose={() => setOpenTrade(null)}
        baseUrl={baseUrl}
      />
    </div>
  );
}

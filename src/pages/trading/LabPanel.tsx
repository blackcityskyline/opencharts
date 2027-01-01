/**
 * Bottom panel → Lab (docs/ROADMAP.md → 52.4).
 *
 * One screen for the paper lab: the accounts with their headline numbers, the
 * selected account's equity curve, drawdown, open positions, trades and the
 * statistics of 42.x grouped by session, hour and symbol. The server answers
 * `GET /api/lab/accounts` and `GET /api/lab/accounts/:id`; this panel only
 * renders them and reloads when `/ws` reports a trade for one of the accounts
 * on screen. Read-only: nothing here places an order.
 */

import { TOKENS } from "../../styles/tokens.ts";
import { useEffect, useMemo, useState } from "react";
import { cn } from "../../lib/utils.ts";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import { journalApi, type JournalStats, type JournalTrade } from "../../ocd/journal.ts";
import {
  curveGeometry,
  labApi,
  type LabDetail,
  type LabEquityPoint,
  type LabRow,
} from "../../ocd/lab.ts";
import { onOcdTrade } from "../../ocd/sync.ts";
import { ExperimentsPanel } from "./ExperimentsPanel.tsx";
import { useAuthStore } from "../../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";

const LAB_VIEW_PREF = "workspace_lab_account";

function money(value: number | null): string {
  if (value == null) return "—";
  const sign = value < 0 ? "−" : "";
  return `${sign}$${Math.abs(value).toFixed(2)}`;
}

function percent(value: number): string {
  return `${(value * 100).toFixed(1)}%`;
}

function statusClass(status: string): string {
  if (status === "active") return "text-emerald-500";
  if (status === "paused") return "text-amber-500";
  return "text-muted-foreground";
}

interface GroupRow {
  key: string;
  stats: JournalStats;
}

/** The statistics engine's answer for one `groupBy`. */
interface GroupAnswer {
  stats: JournalStats;
  groups?: GroupRow[];
}

const GROUPS = ["session", "hour", "symbol"] as const;
type GroupKey = (typeof GROUPS)[number];

export function LabPanel({ baseUrl = ocdBaseUrl() }: { baseUrl?: string }) {
  const userId = useAuthStore((s) => s.user?.id);
  const [rows, setRows] = useState<LabRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(
    () => readTraderPrefs(userId)[LAB_VIEW_PREF] || null,
  );
  useEffect(() => {
    if (!selected) return;
    const prefs = readTraderPrefs(userId);
    if (prefs[LAB_VIEW_PREF] !== selected) {
      writeTraderPrefs({ ...prefs, [LAB_VIEW_PREF]: selected }, userId);
    }
  }, [selected, userId]);
  const [detail, setDetail] = useState<LabDetail | null>(null);
  const [stats, setStats] = useState<JournalStats | null>(null);
  const [groups, setGroups] = useState<Record<GroupKey, GroupRow[]>>({
    session: [],
    hour: [],
    symbol: [],
  });
  const [trades, setTrades] = useState<JournalTrade[]>([]);
  const [compare, setCompare] = useState<string[]>([]);
  // 52.5: finish and clone, plus the note and the goal flag they ask for.
  const [action, setAction] = useState<null | "finish" | "clone">(null);
  const [note, setNote] = useState("");
  const [copyGoal, setCopyGoal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [curveById, setCurveById] = useState<Record<string, LabEquityPoint[]>>({});
  const [initialById, setInitialById] = useState<Record<string, number>>({});
  const [tick, setTick] = useState(0);

  // The account list; a trade event bumps `tick` and reloads it.
  useEffect(() => {
    let cancelled = false;
    void labApi
      .list(baseUrl)
      .then((fresh) => {
        if (cancelled) return;
        setRows(fresh);
        setError(null);
        setSelected((current) =>
          current && fresh.some((row) => row.account.id === current)
            ? current
            : (fresh[0]?.account.id ?? null),
        );
      })
      .catch((problem: unknown) => {
        if (cancelled) return;
        setError(problem instanceof Error ? problem.message : "the lab could not be read");
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl, tick]);

  // The account page plus the statistics of 42.x for the same filter.
  useEffect(() => {
    if (!selected) return;
    let cancelled = false;
    const id = selected;
    void Promise.all([
      labApi.get(id, baseUrl),
      journalApi.stats({ accounts: id }, baseUrl),
      journalApi.stats({ accounts: id, groupBy: "session" }, baseUrl),
      journalApi.stats({ accounts: id, groupBy: "hour" }, baseUrl),
      journalApi.stats({ accounts: id, groupBy: "symbol" }, baseUrl),
      journalApi.list({ accounts: id, limit: 20 }, baseUrl),
    ])
      .then(([one, plain, bySession, byHour, bySymbol, list]) => {
        if (cancelled) return;
        setDetail(one);
        setCurveById((current) => ({ ...current, [id]: one.curve }));
        setInitialById((current) => ({ ...current, [id]: one.initialBalance }));
        setStats((plain as GroupAnswer).stats);
        setGroups({
          session: (bySession as GroupAnswer).groups ?? [],
          hour: (byHour as GroupAnswer).groups ?? [],
          symbol: (bySymbol as GroupAnswer).groups ?? [],
        });
        setTrades(list.trades);
        setError(null);
      })
      .catch((problem: unknown) => {
        if (cancelled) return;
        setError(problem instanceof Error ? problem.message : "the account could not be read");
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl, selected, tick]);

  // A fill on any account on screen reloads the page it belongs to.
  useEffect(() => {
    const ids = (rows ?? []).map((row) => row.account.id);
    if (ids.length === 0) return;
    const onChange = (trade: { account: string }) => {
      if (!ids.includes(trade.account)) return;
      setTick((value) => value + 1);
    };
    // The OCD build's paper trades arrive on the server socket, not the
    // adapter bus (`onOcdTrade`, src/ocd/sync.ts).
    return onOcdTrade(onChange);
  }, [rows]);

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await work();
      setAction(null);
      setNote("");
      setCopyGoal(false);
      setTick((value) => value + 1);
    } catch (problem) {
      setError(problem instanceof Error ? problem.message : "the lab could not be written");
    } finally {
      setBusy(false);
    }
  };

  const download = async (format: "obsidian" | "csv") => {
    if (!detail) return;
    try {
      const blob = await labApi.export(detail.account.id, format, baseUrl);
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = `lab-${detail.account.id}-${format}.zip`;
      link.click();
      URL.revokeObjectURL(url);
    } catch (problem) {
      setError(problem instanceof Error ? problem.message : "export failed");
    }
  };

  const toggleCompare = (id: string) => {
    if (compare.includes(id)) {
      setCompare(compare.filter((one) => one !== id));
      return;
    }
    setCompare([...compare, id].slice(-4));
    if (!curveById[id]) {
      void labApi
        .get(id, baseUrl)
        .then((one) => {
          setCurveById((current) => ({ ...current, [id]: one.curve }));
          setInitialById((current) => ({ ...current, [id]: one.initialBalance }));
        })
        .catch(() => undefined);
    }
  };

  const series = useMemo(
    () =>
      compare.map((id) => {
        const row = rows?.find((one) => one.account.id === id);
        return {
          id,
          label: row?.account.label ?? id,
          values: (curveById[id] ?? []).map((point) => ({ ts: point.ts, equity: point.equity })),
          // The label says "starting equity", so that is the base, not the
          // first sample (a fill can be the first row).
          base: initialById[id],
        };
      }),
    [compare, curveById, initialById, rows],
  );
  const compared = useMemo(() => curveGeometry(series), [series]);
  const own = useMemo(
    () =>
      detail
        ? curveGeometry([
            { id: detail.account.id, label: detail.account.label, values: detail.curve },
          ])
        : null,
    [detail],
  );

  if (error) {
    return (
      <div className="flex h-full min-h-0 flex-col overflow-y-auto">
        <p role="alert" className="p-3 text-xs text-red-500">
          {error}
        </p>
        <ExperimentsPanel baseUrl={baseUrl} />
      </div>
    );
  }
  if (rows === null) {
    return (
      <div className="flex h-full min-h-0 flex-col overflow-y-auto">
        <p className="p-3 text-xs text-muted-foreground">Loading the lab…</p>
        <ExperimentsPanel baseUrl={baseUrl} />
      </div>
    );
  }
  if (rows.length === 0) {
    return (
      <div className="flex h-full min-h-0 flex-col overflow-y-auto">
        <p className="p-3 text-xs text-muted-foreground">
          No lab accounts yet. Create a paper account to start one.
        </p>
        <ExperimentsPanel baseUrl={baseUrl} />
      </div>
    );
  }

  const cost = detail?.account.costModel;
  const active = rows.filter((row) => row.account.status !== "finished");
  const history = rows.filter((row) => row.account.status === "finished");

  return (
    <div className="flex h-full min-h-0 text-xs">
      <ul aria-label="Lab accounts" className="w-64 shrink-0 overflow-y-auto border-r border-border/40">
        {active.map((row) => (
          <li key={row.account.id}>
            <button
              type="button"
              onClick={() => setSelected(row.account.id)}
              className={cn(
                "flex w-full flex-col gap-0.5 border-b border-border/20 px-2 py-1.5 text-left hover:bg-accent/40",
                selected === row.account.id && "bg-accent/60",
              )}
            >
              <span className="flex items-center gap-1">
                <span className="truncate text-foreground">{row.account.label}</span>
                <span className={cn("ml-auto text-[10px] uppercase", statusClass(row.account.status))}>
                  {row.account.status}
                </span>
              </span>
              <span className="flex items-center gap-2 text-[10px] text-muted-foreground tabular-nums">
                <span>{money(row.equity)}</span>
                <span className={row.drawdown > 0 ? "text-red-500" : ""}>
                  DD {money(-row.drawdown)}
                </span>
                <span>{row.openPositions} open</span>
              </span>
            </button>
            <label className="flex items-center gap-1 px-2 pb-1 text-[10px] text-muted-foreground">
              <input
                type="checkbox"
                aria-label={`Compare ${row.account.label}`}
                checked={compare.includes(row.account.id)}
                onChange={() => toggleCompare(row.account.id)}
              />
              compare
            </label>
          </li>
        ))}
        {history.length > 0 && (
          <li className="border-y border-border/40 bg-muted/30 px-2 py-1 text-[10px] uppercase text-muted-foreground">
            History
          </li>
        )}
        {history.map((row) => (
          <li key={row.account.id}>
            <button
              type="button"
              onClick={() => setSelected(row.account.id)}
              className={cn(
                "flex w-full flex-col gap-0.5 border-b border-border/20 px-2 py-1.5 text-left hover:bg-accent/40",
                selected === row.account.id && "bg-accent/60",
              )}
            >
              <span className="flex items-center gap-1">
                <span className="truncate text-foreground">{row.account.label}</span>
                <span className="ml-auto text-[10px] uppercase text-muted-foreground">finished</span>
              </span>
              <span className="flex items-center gap-2 text-[10px] text-muted-foreground tabular-nums">
                <span>{money(row.equity)}</span>
                <span>DD {money(-row.drawdown)}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>

      <div className="min-w-0 flex-1 overflow-y-auto p-2">
        {compare.length > 0 && (
          <section aria-label="Equity compare" className="mb-2 rounded-md border border-border/40 p-2">
            <span className="text-[10px] text-muted-foreground">
              Compare · normalized to each account&apos;s starting equity
            </span>
            <svg viewBox={`0 0 ${compared.width} ${compared.height}`} className="h-16 w-full">
              {compared.lines.map((line) => (
                <polyline
                  key={line.id}
                  data-series={line.id}
                  fill="none"
                  stroke={line.color}
                  strokeWidth={0.8}
                  vectorEffect="non-scaling-stroke"
                  points={line.points}
                />
              ))}
            </svg>
            <div className="flex flex-wrap gap-3 text-[10px]">
              {compared.lines.map((line) => (
                <span key={line.id} style={{ color: line.color }}>
                  {line.label} {(line.last * 100 - 100).toFixed(2)}%
                </span>
              ))}
            </div>
          </section>
        )}

        {detail === null ? (
          <p className="text-muted-foreground">Pick an account.</p>
        ) : (
          <>
            <header className="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
              <span className="text-sm text-foreground">{detail.account.label}</span>
              <span className={cn("text-[10px] uppercase", statusClass(detail.account.status))}>
                {detail.account.status}
              </span>
              <span className="text-[10px] text-muted-foreground">{detail.account.kind}</span>
              <span className="ml-auto tabular-nums">
                {money(detail.equity)} · DD {money(detail.drawdown)}
              </span>
            </header>
            <div className="flex flex-wrap items-center gap-1 text-[10px]">
              {detail.account.status !== "finished" && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => setAction(action === "finish" ? null : "finish")}
                  className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
                >
                  Finish
                </button>
              )}
              <button
                type="button"
                disabled={busy}
                onClick={() => setAction(action === "clone" ? null : "clone")}
                className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
              >
                Clone
              </button>
              <button
                type="button"
                onClick={() => void download("obsidian")}
                className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
              >
                Export markdown
              </button>
              <button
                type="button"
                onClick={() => void download("csv")}
                className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
              >
                Export CSV
              </button>
            </div>
            {action === "finish" && (
              <form
                aria-label="Finish account"
                className="mt-1 flex flex-wrap items-center gap-1 text-[10px]"
                onSubmit={(event) => {
                  event.preventDefault();
                  void run(() => labApi.finish(detail.account.id, note, baseUrl));
                }}
              >
                <input
                  aria-label="Closing note"
                  value={note}
                  onChange={(event) => setNote(event.target.value)}
                  placeholder="what this round showed"
                  className="min-w-40 flex-1 rounded border border-border/60 bg-background px-1.5 py-0.5"
                />
                <button
                  type="submit"
                  disabled={busy || note.trim() === ""}
                  className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
                >
                  Finish
                </button>
                <span className="text-muted-foreground">read-only afterwards</span>
              </form>
            )}
            {action === "clone" && (
              <form
                aria-label="Clone account"
                className="mt-1 flex flex-wrap items-center gap-2 text-[10px]"
                onSubmit={(event) => {
                  event.preventDefault();
                  void run(() => labApi.clone(detail.account.id, copyGoal, baseUrl));
                }}
              >
                <label className="flex items-center gap-1">
                  <input
                    type="checkbox"
                    checked={copyGoal}
                    onChange={(event) => setCopyGoal(event.target.checked)}
                  />
                  copy the goal text
                </label>
                <button
                  type="submit"
                  disabled={busy}
                  className="rounded border border-border/60 px-1.5 py-0.5 hover:bg-accent/40"
                >
                  Clone
                </button>
              </form>
            )}
            {detail.account.goal && (
              <p className="text-[10px] text-muted-foreground">{detail.account.goal}</p>
            )}
            {cost && (
              <p data-cost-features className="text-[10px] text-muted-foreground">
                spread {cost.spread === "archive" ? "from the archive" : `${cost.spreadPips} pips`}
                {" · "}commission ${cost.commissionPerLot.toFixed(2)}/lot
                {" · "}slippage {cost.slippagePips} pips
                {/* 52.7: nobody should read a lab result as swap-inclusive. */}
                {" · "}
                <span data-swap-note>
                  {!cost.swap
                    ? "swap off"
                    : (cost.swapLong ?? 0) !== 0 || (cost.swapShort ?? 0) !== 0
                      ? "swap charged"
                      : "swap: not charged"}
                </span>
                {" · "}conversion: live cross
                {detail.unpriced && detail.unpriced.length > 0 ? (
                  <span data-unpriced className="text-amber-500">
                    {" · "}unpriced: {detail.unpriced.join(", ")}
                  </span>
                ) : null}
                {" · "}
                {detail.account.leverage > 0
                  ? `margin: ${detail.account.leverage}x`
                  : "margin not modelled"}
              </p>
            )}

            <svg
              aria-label="Equity curve"
              viewBox={`0 0 ${compared.width} ${compared.height}`}
              className="mt-1 h-16 w-full"
            >
              <polyline
                data-series={detail.account.id}
                fill="none"
                stroke={TOKENS.labLine}
                strokeWidth={0.8}
                vectorEffect="non-scaling-stroke"
                points={own?.lines[0]?.points}
              />
            </svg>

            {stats && (
              <div className="mt-1 flex flex-wrap gap-x-3 gap-y-0.5 text-[10px] text-muted-foreground">
                <span>
                  Trades <span className="tabular-nums text-foreground">{stats.count}</span>
                </span>
                <span>
                  Win rate <span className="tabular-nums text-foreground">{percent(stats.winRate)}</span>
                </span>
                <span>
                  Avg R <span className="tabular-nums text-foreground">{stats.avgR.toFixed(2)}</span>
                </span>
                <span>
                  Expectancy <span className="tabular-nums text-foreground">{money(stats.expectancy)}</span>
                </span>
                <span>
                  PF{" "}
                  <span className="tabular-nums text-foreground">
                    {stats.profitFactor == null ? "—" : stats.profitFactor.toFixed(2)}
                  </span>
                </span>
                <span>
                  Net{" "}
                  <span className={cn("tabular-nums", stats.net >= 0 ? "text-emerald-500" : "text-red-500")}>
                    {money(stats.net)}
                  </span>
                </span>
                <span>
                  Max DD <span className="tabular-nums text-foreground">{money(stats.maxDrawdown)}</span>
                </span>
              </div>
            )}

            <div className="mt-1 flex flex-wrap gap-x-7 gap-y-0.5">
              {GROUPS.map((key) => (
                <div key={key} className="text-[10px] text-muted-foreground">
                  <span className="uppercase">{key}: </span>
                  {groups[key].length === 0
                    ? "—"
                    : groups[key].map((group) => (
                        <span key={group.key} className="mr-2">
                          {group.key}{" "}
                          <span className="tabular-nums text-foreground">{group.stats.count}</span>
                          {" · "}
                          <span className="tabular-nums text-foreground">{money(group.stats.net)}</span>
                        </span>
                      ))}
                </div>
              ))}
            </div>

            {detail.positions.length > 0 && (
              <table className="mt-2 w-full text-[10px]">
                <caption className="text-left text-muted-foreground">Open positions</caption>
                <thead>
                  <tr className="text-muted-foreground">
                    <th className="text-left font-normal">Symbol</th>
                    <th className="text-left font-normal">Side</th>
                    <th className="text-right font-normal">Lots</th>
                    <th className="text-right font-normal">Entry</th>
                  </tr>
                </thead>
                <tbody>
                  {detail.positions.map((position) => (
                    <tr key={position.id}>
                      <td>{position.symbol}</td>
                      <td>{position.side}</td>
                      <td className="text-right tabular-nums">{position.lots}</td>
                      <td className="text-right tabular-nums">{position.entry}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}

            <table className="mt-2 w-full text-[10px]">
              <caption className="text-left text-muted-foreground">Trades</caption>
              <thead>
                <tr className="text-muted-foreground">
                  <th className="text-left font-normal">Opened</th>
                  <th className="text-left font-normal">Symbol</th>
                  <th className="text-left font-normal">Side</th>
                  <th className="text-right font-normal">Lots</th>
                  <th className="text-right font-normal">Net</th>
                </tr>
              </thead>
              <tbody>
                {trades.length === 0 ? (
                  <tr>
                    <td colSpan={5} className="text-muted-foreground">
                      No trades yet.
                    </td>
                  </tr>
                ) : (
                  trades.map((trade) => (
                    <tr key={trade.id}>
                      <td className="tabular-nums">
                        {new Date(trade.openedAt * 1000).toISOString().slice(0, 16).replace("T", " ")}
                      </td>
                      <td>{trade.symbol}</td>
                      <td>{trade.side}</td>
                      <td className="text-right tabular-nums">{trade.lotsTotal}</td>
                      <td
                        className={cn(
                          "text-right tabular-nums",
                          trade.net >= 0 ? "text-emerald-500" : "text-red-500",
                        )}
                      >
                        {money(trade.net)}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </>
        )}
        <ExperimentsPanel baseUrl={baseUrl} />
      </div>
    </div>
  );
}

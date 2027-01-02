/**
 * The recorded-run list (docs/ROADMAP.md → 56.8).
 *
 * Two records can be selected and are compared field by field; an equal result
 * hash is the answer to "does a re-run reproduce the numbers". Re-run queues
 * the record's own source and config on the backtest queue of 56.7.
 */

import { Fragment, useCallback, useEffect, useState } from "react";
import { cn } from "../../lib/utils.ts";
import {
  experimentsApi,
  type ExperimentGroup,
  type ExperimentReport,
  type ExperimentRun,
  type ExperimentTrade,
} from "../../ocd/experiments.ts";
import { focusReportTrade, showReportTrades } from "../../ocd/report-overlay.ts";

function short(hash?: string): string {
  return hash ? hash.slice(0, 8) : "—";
}

function money(value?: number): string {
  if (value == null) return "—";
  return `$${value.toFixed(2)}`;
}

function label(run: ExperimentRun): string {
  return run.strategy?.name ?? `run ${run.id}`;
}

/** Display text, and the raw value the comparison uses: `short()` and `money()`
 *  hide the digits that make two runs different. */
function pairs(run: ExperimentRun): Array<[string, string, unknown]> {
  return [
    ["Strategy", label(run), label(run)],
    ["Source hash", short(run.strategy?.hash), run.strategy?.hash ?? null],
    ["Symbol", run.symbol ?? "—", run.symbol ?? null],
    ["Steps", String(run.dataRange?.steps ?? "—"), run.dataRange?.steps ?? null],
    ["Trades", String(run.summary?.trades ?? 0), run.summary?.trades ?? null],
    ["Balance", money(run.summary?.balance), run.summary?.balance ?? null],
    ["Equity", money(run.summary?.equity), run.summary?.equity ?? null],
    ["Result hash", short(run.resultHash), run.resultHash ?? null],
  ];
}

function percent(value: number): string {
  return `${(value * 100).toFixed(1)}%`;
}

function stat(value: number | null, digits = 2): string {
  return value == null ? "—" : value.toFixed(digits);
}

function equityPath(values: number[], flip = false): string {
  const low = Math.min(...values, 0);
  const high = Math.max(...values, 0);
  const span = high - low || 1;
  return values
    .map((value, index) => {
      const x = (index / Math.max(values.length - 1, 1)) * 100;
      const y = 28 - ((value - low) / span) * 26;
      return `${index === 0 ? "M" : "L"}${x.toFixed(2)},${(flip ? 2 + (28 - y) : y).toFixed(2)}`;
    })
    .join(" ");
}

function withDrawdown(values: number[]): number[] {
  const drawdown: number[] = [];
  let peak = 0;
  for (const value of values) {
    peak = Math.max(peak, value);
    drawdown.push(peak - value);
  }
  return drawdown;
}

/** Equity and drawdown from the stats engine's own points. */
function EquityCurve({ points }: { points: ExperimentReport["stats"]["equity"] }) {
  if (points.length < 2) return <p className="text-xs text-muted-foreground">No closed trades.</p>;
  const equity = points.map((point) => point.net);
  const drawdown = withDrawdown(equity);
  return (
    <div className="grid grid-cols-2 gap-2">
      <figure>
        <figcaption className="text-[11px] uppercase text-muted-foreground">Equity</figcaption>
        <svg viewBox="0 0 100 30" className="h-14 w-full" role="img" aria-label="equity curve">
          <path d={equityPath(equity)} fill="none" className="stroke-sky-500" strokeWidth="0.7" />
        </svg>
      </figure>
      <figure>
        <figcaption className="text-[11px] uppercase text-muted-foreground">Drawdown</figcaption>
        <svg viewBox="0 0 100 30" className="h-14 w-full" role="img" aria-label="drawdown curve">
          <path d={equityPath(drawdown, true)} fill="none" className="stroke-rose-500" strokeWidth="0.7" />
        </svg>
      </figure>
    </div>
  );
}

/** R distribution: the engine's per-trade R, bucketed. */
function RDistribution({ trades }: { trades: ExperimentTrade[] }) {
  const values = trades.map((trade) => trade.r).filter((r): r is number => r != null);
  if (values.length === 0) {
    return (
      <p className="text-[11px] text-muted-foreground">
        No R: the strategy attached no stop at entry, so there is no honest risk denominator.
      </p>
    );
  }
  const buckets: Array<[string, number]> = [
    ["< -1", values.filter((r) => r < -1).length],
    ["-1..0", values.filter((r) => r >= -1 && r < 0).length],
    ["0..1", values.filter((r) => r >= 0 && r < 1).length],
    ["1..2", values.filter((r) => r >= 1 && r < 2).length],
    ["≥ 2", values.filter((r) => r >= 2).length],
  ];
  const top = Math.max(...buckets.map(([, count]) => count), 1);
  return (
    <div>
      <h4 className="text-[11px] uppercase text-muted-foreground">R distribution</h4>
      {buckets.map(([label, count]) => (
        <div key={label} className="flex items-center gap-2 text-xs">
          <span className="w-10 font-mono text-muted-foreground">{label}</span>
          <span className="h-1.5 rounded-control bg-sky-500" style={{ width: `${(count / top) * 100}%` }} />
          <span className="tabular-nums">{count}</span>
        </div>
      ))}
    </div>
  );
}

function GroupTable({ title, groups }: { title: string; groups: ExperimentGroup[] }) {
  return (
    <div>
      <h4 className="text-[11px] uppercase text-muted-foreground">{title}</h4>
      <table className="w-full text-left text-xs">
        <tbody>
          {groups.map((group) => (
            <tr key={group.key} className="border-t border-outline">
              <td className="py-0.5 font-mono">{group.key}</td>
              <td className="text-right">{group.stats.count}</td>
              <td className="text-right">{percent(group.stats.winRate)}</td>
              <td className="text-right tabular-nums">{money(group.stats.net)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function RunReport({ report }: { report: ExperimentReport }) {
  const trades = report.stats.count;
  const [step, setStep] = useState(0);
  const onChart = () =>
    showReportTrades(
      report.symbol ?? "",
      report.trades.map((trade) => ({
        symbol: trade.symbol,
        side: trade.side,
        lots: trade.lots,
        entry: trade.entry,
        exit: trade.exit,
        openedAt: trade.openedAt,
        closedAt: trade.closedAt,
        net: trade.net,
      })),
    );
  const stepThrough = () => {
    if (report.trades.length === 0) return;
    const next = (step + 1) % report.trades.length;
    setStep(next);
    focusReportTrade(next);
  };
  const mae =
    report.trades.length > 0
      ? report.trades.reduce((sum, trade) => sum + (trade.mae ?? 0), 0) / report.trades.length
      : null;
  const mfe =
    report.trades.length > 0
      ? report.trades.reduce((sum, trade) => sum + (trade.mfe ?? 0), 0) / report.trades.length
      : null;
  return (
    <section className="mt-3 rounded-control border border-outline p-3" aria-label="Run report">
      <header className="mb-2 flex items-center justify-between">
        <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          Report {report.run}
        </h3>
        <div className="flex items-center gap-2">
          <button
            type="button"
            className="rounded-control border border-outline px-2 py-0.5 text-[11px] hover:bg-muted"
            onClick={onChart}
          >
            Show on chart
          </button>
          <button
            type="button"
            className="rounded-control border border-outline px-2 py-0.5 text-[11px] hover:bg-muted"
            onClick={stepThrough}
          >
            Step {step + 1}/{report.trades.length || 0}
          </button>
          {report.trials ? (
            <span className="text-[11px] text-muted-foreground">
              {report.trials} parameter sets tried
            </span>
          ) : null}
          <span className="font-mono text-[11px] text-muted-foreground">
            {short(report.resultHash)}
          </span>
        </div>
      </header>
      <dl className="mb-2 grid grid-cols-4 gap-2 text-xs">
        <div>
          <dt className="text-muted-foreground">Trades</dt>
          <dd className="tabular-nums">{trades}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Win rate</dt>
          <dd className="tabular-nums">{percent(report.stats.winRate)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Expectancy</dt>
          <dd className="tabular-nums">{money(report.stats.expectancy)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Profit factor</dt>
          <dd className="tabular-nums">{stat(report.stats.profitFactor)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Net</dt>
          <dd className="tabular-nums">{money(report.stats.net)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Max drawdown</dt>
          <dd className="tabular-nums">{money(report.stats.maxDrawdown)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">Avg R</dt>
          <dd className="tabular-nums">
            {report.trades.some((trade) => trade.r != null) ? stat(report.stats.avgR) : "—"}
          </dd>
        </div>
        <div>
          <dt className="text-muted-foreground">MFE / MAE</dt>
          <dd className="tabular-nums">
            {stat(mfe, 4)} / {stat(mae, 4)}
          </dd>
        </div>
      </dl>
      <EquityCurve points={report.stats.equity} />
      <div className="mt-2">
        <RDistribution trades={report.trades} />
      </div>
      <div className="mt-2 grid grid-cols-3 gap-3">
        <GroupTable title="Session" groups={report.groups.session} />
        <GroupTable title="Hour (UTC)" groups={report.groups.hour} />
        <GroupTable title="Weekday" groups={report.groups.weekday} />
      </div>
      <table className="mt-2 w-full text-left text-xs">
        <thead className="text-muted-foreground">
          <tr>
            <th className="py-1">Closed</th>
            <th>Side</th>
            <th className="text-right">Lots</th>
            <th className="text-right">Entry</th>
            <th className="text-right">Exit</th>
            <th className="text-right">Net</th>
            <th className="text-right">R</th>
            <th className="text-right">MFE</th>
            <th className="text-right">MAE</th>
          </tr>
        </thead>
        <tbody>
          {report.trades.map((trade, index) => (
            <tr key={`${trade.openedAt}-${index}`} className="border-t border-outline">
              <td className="py-0.5 font-mono">
                {new Date(trade.closedAt * 1000).toISOString().slice(0, 16).replace("T", " ")}
              </td>
              <td>{trade.side}</td>
              <td className="text-right tabular-nums">{trade.lots}</td>
              <td className="text-right tabular-nums">{trade.entry.toFixed(5)}</td>
              <td className="text-right tabular-nums">{trade.exit.toFixed(5)}</td>
              <td className="text-right tabular-nums">{money(trade.net)}</td>
              <td className="text-right tabular-nums">{stat(trade.r ?? null)}</td>
              <td className="text-right tabular-nums">{stat(trade.mfe ?? null, 4)}</td>
              <td className="text-right tabular-nums">{stat(trade.mae ?? null, 4)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

export function ExperimentsPanel({ baseUrl }: { baseUrl: string }) {
  const [runs, setRuns] = useState<ExperimentRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [detail, setDetail] = useState<ExperimentRun[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const [report, setReport] = useState<ExperimentReport | null>(null);

  const load = useCallback(async () => {
    try {
      setError(null);
      setRuns(await experimentsApi.list(baseUrl));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [baseUrl]);

  useEffect(() => {
    let live = true;
    experimentsApi
      .list(baseUrl)
      .then((answer) => {
        if (live) setRuns(answer);
      })
      .catch((cause) => {
        if (live) setError(cause instanceof Error ? cause.message : String(cause));
      });
    return () => {
      live = false;
    };
  }, [baseUrl]);

  const toggle = async (id: string) => {
    setNotice(null);
    const next = selected.includes(id)
      ? selected.filter((item) => item !== id)
      : [...selected, id].slice(-2);
    setSelected(next);
    if (next.length < 2) {
      setDetail([]);
      return;
    }
    try {
      setDetail(await Promise.all(next.map((run) => experimentsApi.get(run, baseUrl))));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openReport = async (id: string) => {
    try {
      setReport(await experimentsApi.report(id, baseUrl));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const rerun = async (id: string) => {
    try {
      const answer = await experimentsApi.rerun(id, baseUrl);
      setNotice(`queued job ${answer.id} — the numbers must match the record`);
      void load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const [left, right] = detail;
  const rows = left ? pairs(left) : [];

  return (
    <section className="mt-4 rounded-control border border-outline p-3" aria-label="Experiment records">
      <header className="mb-2 flex items-center justify-between">
        <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          Experiments
        </h3>
        <button
          type="button"
          className="text-xs text-muted-foreground hover:text-foreground"
          onClick={() => void load()}
        >
          refresh
        </button>
      </header>

      {error && <p className="mb-2 text-xs text-red-500">{error}</p>}
      {notice && <p className="mb-2 text-xs text-emerald-500">{notice}</p>}
      {runs && runs.length === 0 && (
        <p className="text-xs text-muted-foreground">No runs recorded yet.</p>
      )}

      {runs && runs.length > 0 && (
        <table className="w-full text-left text-xs">
          <thead className="text-muted-foreground">
            <tr>
              <th className="w-6" />
              <th className="py-1">Run</th>
              <th>Strategy</th>
              <th>Symbol</th>
              <th className="text-right">Trades</th>
              <th className="text-right">Balance</th>
              <th>Hash</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {runs.map((run) => (
              <tr key={run.id} className="border-t border-outline">
                <td>
                  <input
                    type="checkbox"
                    aria-label={`compare ${run.id}`}
                    checked={selected.includes(run.id)}
                    onChange={() => void toggle(run.id)}
                  />
                </td>
                <td className="py-1 font-mono">{run.id}</td>
                <td>{label(run)}</td>
                <td>{run.symbol ?? "—"}</td>
                <td className="text-right">{run.summary?.trades ?? 0}</td>
                <td className="text-right">{money(run.summary?.balance)}</td>
                <td className="font-mono">{short(run.resultHash)}</td>
                <td className="text-right">
                  <button
                    type="button"
                    className="mr-1 rounded-control border border-outline px-2 py-0.5 hover:bg-muted"
                    onClick={() => void openReport(run.id)}
                  >
                    Report
                  </button>
                  <button
                    type="button"
                    className="rounded-control border border-outline px-2 py-0.5 hover:bg-muted"
                    onClick={() => void rerun(run.id)}
                  >
                    Re-run
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      {report && <RunReport report={report} />}

      {left && right && (
        <div className="mt-3 grid grid-cols-[8rem_1fr_1fr] gap-x-2 gap-y-1 text-xs">
          <span className="text-muted-foreground">field</span>
          <span className="font-mono text-muted-foreground">{left.id}</span>
          <span className="font-mono text-muted-foreground">{right.id}</span>
          {rows.map(([name, value, raw], row) => {
            const [other, otherRaw] = pairs(right)[row]!.slice(1) as [string, unknown];
            return (
              <Fragment key={name}>
                <span className="text-muted-foreground">{name}</span>
                <span className="font-mono">{value}</span>
                <span
                  className={cn(
                    "font-mono",
                    raw === otherRaw ? "text-emerald-500" : "text-amber-500",
                  )}
                >
                  {other}
                </span>
              </Fragment>
            );
          })}
        </div>
      )}
    </section>
  );
}

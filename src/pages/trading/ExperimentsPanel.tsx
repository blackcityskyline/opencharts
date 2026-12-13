/**
 * The recorded-run list (docs/ROADMAP.md → 56.8).
 *
 * Two records can be selected and are compared field by field; an equal result
 * hash is the answer to "does a re-run reproduce the numbers". Re-run queues
 * the record's own source and config on the backtest queue of 56.7.
 */

import { Fragment, useCallback, useEffect, useState } from "react";
import { cn } from "../../lib/utils.ts";
import { experimentsApi, type ExperimentRun } from "../../ocd/experiments.ts";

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

export function ExperimentsPanel({ baseUrl }: { baseUrl: string }) {
  const [runs, setRuns] = useState<ExperimentRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [detail, setDetail] = useState<ExperimentRun[]>([]);
  const [notice, setNotice] = useState<string | null>(null);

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
    <section className="mt-4 rounded-md border border-border p-3" aria-label="Experiment records">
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
              <tr key={run.id} className="border-t border-border/60">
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
                    className="rounded border border-border px-2 py-0.5 hover:bg-muted"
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

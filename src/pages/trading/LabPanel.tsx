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
import { useEffect, useMemo, useState, type FormEvent } from "react";
import { cn } from "../../lib/utils.ts";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import { journalApi, type JournalStats, type JournalTrade } from "../../ocd/journal.ts";
import {
  curveGeometry,
  labApi,
  type LabDetail,
  type LabEquityPoint,
  type LabNote,
  type LabOrder,
  type LabRow,
} from "../../ocd/lab.ts";
import { onOcdTrade } from "../../ocd/sync.ts";
import { replayApi, type ReplaySession } from "../../ocd/replay.ts";
import { ExperimentsPanel } from "./ExperimentsPanel.tsx";
import { ReplayTransport } from "./ReplayTransport.tsx";
import { useAuthStore, useTradingStore } from "../../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { uid } from "../../lib/uid.ts";
import { focusLabTrade } from "./lab-trade-chart.ts";
import { LAB_POSITION_REFRESH_EVENT } from "../../lib/lab-position-trade.ts";
import { Button } from "../../components/ui/button.tsx";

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

export function LabPanel({
  baseUrl = ocdBaseUrl(),
  symbol,
  lastBarDate,
  onSelectedChange,
}: {
  baseUrl?: string;
  symbol?: string;
  lastBarDate?: string;
  onSelectedChange?: (id: string | null) => void;
}) {
  const userId = useAuthStore((s) => s.user?.id);
  const storeSymbol = useTradingStore((s) => s.selectedSymbol);
  const activeSymbol = (symbol ?? storeSymbol ?? "EURUSD").trim().toUpperCase();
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
  useEffect(() => {
    onSelectedChange?.(selected);
  }, [selected, onSelectedChange]);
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
  // 77.2: the Lab's own order ticket. It posts to the paper route with the
  // selected lab account, never the Terminal's broker account.
  const [orderSide, setOrderSide] = useState<"buy" | "sell">("buy");
  const [orderKind, setOrderKind] = useState<"market" | "limit" | "stop">("market");
  const [orderLots, setOrderLots] = useState("0.1");
  const [orderPrice, setOrderPrice] = useState("");
  const [orderStop, setOrderStop] = useState("");
  const [orderTake, setOrderTake] = useState("");
  const [sessions, setSessions] = useState<ReplaySession[]>([]);
  const [tagDraft, setTagDraft] = useState("");
  const [newNote, setNewNote] = useState("");
  const [editingNote, setEditingNote] = useState<string | null>(null);
  const [editNoteBody, setEditNoteBody] = useState("");
  const [actionError, setActionError] = useState<string | null>(null);
  // 80.5: the first-run form; defaults are filled so one click creates.
  const [createName, setCreateName] = useState("Paper lab");
  const [createBalance, setCreateBalance] = useState("10000");
  const [createCurrency, setCreateCurrency] = useState("USD");
  const [createTags, setCreateTags] = useState("");
  const [createDescription, setCreateDescription] = useState("");
  const [createGoal, setCreateGoal] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);
  const [tradeDetails, setTradeDetails] = useState<
    Record<string, { note: string; tags: JournalTrade["tags"] }>
  >({});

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

  // 78.3: each trade row shows its latest note and tags from the journal.
  useEffect(() => {
    if (!selected || trades.length === 0) return;
    let cancelled = false;
    void Promise.all(
      trades.map((trade) =>
        journalApi
          .detail(trade.id, baseUrl)
          .then((detail) => ({
            id: trade.id,
            note: detail.notes[detail.notes.length - 1]?.bodyMd ?? "",
            tags: detail.tags,
          }))
          .catch(() => null),
      ),
    ).then((rows) => {
      if (cancelled) return;
      const next: Record<string, { note: string; tags: JournalTrade["tags"] }> = {};
      for (const row of rows) {
        if (row) next[row.id] = { note: row.note, tags: row.tags };
      }
      setTradeDetails(next);
    });
    return () => {
      cancelled = true;
    };
  }, [trades, baseUrl, selected]);

  const updateDetailAccount = (patch: Partial<LabDetail["account"]>) => {
    setDetail((current) =>
      current ? { ...current, account: { ...current.account, ...patch } } : current,
    );
    setRows((current) =>
      current
        ? current.map((row) =>
            row.account.id === detail?.account.id
              ? { ...row, account: { ...row.account, ...patch } }
              : row,
          )
        : current,
    );
  };

  const saveTags = async (tags: string[]) => {
    if (!detail) return;
    try {
      await labApi.setTags(detail.account.id, tags, baseUrl);
      updateDetailAccount({ tags });
      setActionError(null);
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "tags could not be saved");
    }
  };

  const addTag = () => {
    const name = tagDraft.trim();
    if (!detail || !name || detail.account.tags.includes(name)) {
      setTagDraft("");
      return;
    }
    setTagDraft("");
    void saveTags([...detail.account.tags, name]);
  };

  const addNote = async () => {
    if (!detail || newNote.trim() === "") return;
    try {
      const created = await labApi.addNote(detail.account.id, newNote.trim(), baseUrl);
      setDetail((current) =>
        current
          ? { ...current, notes: [created, ...(current.notes ?? [])] }
          : current,
      );
      setNewNote("");
      setActionError(null);
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "the note could not be saved");
    }
  };

  const saveNoteEdit = async (note: LabNote) => {
    if (!detail || editNoteBody.trim() === "") return;
    try {
      const updated = await labApi.editNote(
        detail.account.id,
        note.id,
        editNoteBody.trim(),
        baseUrl,
      );
      setDetail((current) =>
        current
          ? {
              ...current,
              notes: (current.notes ?? []).map((one) =>
                one.id === note.id ? updated : one,
              ),
            }
          : current,
      );
      setEditingNote(null);
      setEditNoteBody("");
      setActionError(null);
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "the note could not be saved");
    }
  };

  const removeNote = async (note: LabNote) => {
    if (!detail) return;
    try {
      await labApi.deleteNote(detail.account.id, note.id, baseUrl);
      setDetail((current) =>
        current
          ? { ...current, notes: (current.notes ?? []).filter((one) => one.id !== note.id) }
          : current,
      );
      setActionError(null);
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "the note could not be deleted");
    }
  };

  const showTradeOnChart = (trade: JournalTrade) => {
    const focus = {
      id: trade.id,
      accountId: selected ?? undefined,
      symbol: trade.symbol,
      side: trade.side === "sell" ? ("short" as const) : ("long" as const),
      entry: trade.entryAvg,
      stop: trade.initialStop,
      take: trade.initialTake,
      exit: trade.exitAvg,
      openedAt: trade.openedAt,
      closedAt: trade.closedAt,
      sessionId: trade.sessionId ?? null,
    };
    useTradingStore.getState().setSelectedSymbol(trade.symbol);
    focusLabTrade(focus);
  };

  // 78.2: replay sessions of the selected account; ending/discarding or a
  // reveal reloads the list.
  useEffect(() => {
    if (!selected) return;
    let cancelled = false;
    const load = () => {
      void replayApi
        .list(selected, baseUrl)
        .then((rows) => {
          if (!cancelled) setSessions(rows);
        })
        .catch(() => {
          if (!cancelled) setSessions([]);
        });
    };
    const onChanged = () => {
      // Revealed bars can fill or close a paper trade: reload the account and
      // its history, not just the session list.
      setTick((value) => value + 1);
    };
    const onPosition = () => setTick((value) => value + 1);
    load();
    window.addEventListener("oc-replay-sessions-changed", onChanged);
    window.addEventListener(LAB_POSITION_REFRESH_EVENT, onPosition);
    return () => {
      cancelled = true;
      window.removeEventListener("oc-replay-sessions-changed", onChanged);
      window.removeEventListener(LAB_POSITION_REFRESH_EVENT, onPosition);
    };
  }, [selected, baseUrl, tick]);

  const createFirstAccount = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    const label = createName.trim();
    const startingBalance = Number(createBalance);
    const currency = createCurrency.trim().toUpperCase();
    if (label === "") {
      setCreateError("Name is required");
      return;
    }
    if (!Number.isFinite(startingBalance) || startingBalance <= 0) {
      setCreateError("Starting balance must be a positive number");
      return;
    }
    if (currency === "") {
      setCreateError("Currency is required");
      return;
    }
    const tags = Array.from(
      new Set(
        createTags
          .split(",")
          .map((tag) => tag.trim())
          .filter((tag) => tag.length > 0),
      ),
    );
    setBusy(true);
    try {
      const created = await labApi.create(
        {
          label,
          startingBalance,
          currency,
          tags,
          description: createDescription.trim(),
          goal: createGoal.trim(),
        },
        baseUrl,
      );
      setCreateError(null);
      setSelected(created.id);
      setRows((current) => {
        if (current && current.some((row) => row.account.id === created.id)) return current;
        return [
          ...(current ?? []),
          {
            account: created,
            balance: startingBalance,
            equity: startingBalance,
            openPositions: 0,
            drawdown: 0,
          },
        ];
      });
      setTick((value) => value + 1);
    } catch (problem) {
      setCreateError(
        problem instanceof Error ? problem.message : "the lab account could not be created",
      );
    } finally {
      setBusy(false);
    }
  };

  const endSession = async (id: string) => {
    setBusy(true);
    try {
      await replayApi.end(id, baseUrl);
      setActionError(null);
      setTick((value) => value + 1);
      window.dispatchEvent(new Event("oc-replay-sessions-changed"));
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "the replay session could not be ended");
    } finally {
      setBusy(false);
    }
  };

  const discardSession = async (id: string) => {
    if (!window.confirm("Discard this replay session and remove its trades?")) return;
    setBusy(true);
    try {
      await replayApi.discard(id, baseUrl);
      setError(null);
      setTick((value) => value + 1);
      window.dispatchEvent(new Event("oc-replay-sessions-changed"));
    } catch (problem) {
      setError(problem instanceof Error ? problem.message : "the replay session could not be discarded");
    } finally {
      setBusy(false);
    }
  };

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

  const placeLabOrder = async (event: FormEvent) => {
    event.preventDefault();
    if (!selected || busy || detail?.account.status === "finished") return;
    const lots = Number(orderLots);
    const price = orderPrice.trim() === "" ? undefined : Number(orderPrice);
    const stop = orderStop.trim() === "" ? undefined : Number(orderStop);
    const take = orderTake.trim() === "" ? undefined : Number(orderTake);
    if (!Number.isFinite(lots) || lots <= 0) {
      setActionError("lots must be a positive number");
      return;
    }
    setBusy(true);
    try {
      const response = await fetch(`${baseUrl}/api/trading/orders`, {
        method: "POST",
        credentials: "include",
        headers: {
          "content-type": "application/json",
          "x-ocd-account": selected,
        },
        body: JSON.stringify({
          idempotencyKey: `lab:${uid().replace(/-/g, "").slice(0, 24)}`,
          symbol: activeSymbol,
          side: orderSide,
          kind: orderKind,
          lots,
          ...(orderKind !== "market" && price != null && Number.isFinite(price)
            ? { price }
            : {}),
          ...(stop != null && Number.isFinite(stop) ? { stop } : {}),
          ...(take != null && Number.isFinite(take) ? { take } : {}),
        }),
      });
      const payload = (await response.json().catch(() => null)) as
        | { error?: { message?: string } }
        | null;
      if (!response.ok) {
        throw new Error(payload?.error?.message ?? `order failed (${response.status})`);
      }
      setActionError(null);
      setTick((value) => value + 1);
    } catch (problem) {
      setActionError(problem instanceof Error ? problem.message : "the order was refused");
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
        <div className="flex flex-col items-center gap-2 p-3 text-xs text-muted-foreground">
          <p>No lab accounts yet.</p>
          <form
            aria-label="New lab account"
            className="grid w-full max-w-md gap-2 rounded-panel border border-outline bg-card p-3 text-left"
            onSubmit={(event) => void createFirstAccount(event)}
          >
            <label className="grid gap-0.5">
              <span>Name</span>
              <input
                aria-label="Name"
                value={createName}
                onChange={(event) => setCreateName(event.target.value)}
                className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
              />
            </label>
            <div className="grid grid-cols-2 gap-2">
              <label className="grid gap-0.5">
                <span>Starting balance</span>
                <input
                  aria-label="Starting balance"
                  value={createBalance}
                  onChange={(event) => setCreateBalance(event.target.value)}
                  inputMode="decimal"
                  className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
                />
              </label>
              <label className="grid gap-0.5">
                <span>Currency</span>
                <input
                  aria-label="Currency"
                  value={createCurrency}
                  onChange={(event) => setCreateCurrency(event.target.value)}
                  className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
                />
              </label>
            </div>
            <label className="grid gap-0.5">
              <span>Tags</span>
              <input
                aria-label="Tags"
                value={createTags}
                onChange={(event) => setCreateTags(event.target.value)}
                placeholder="swing, london"
                className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
              />
            </label>
            <label className="grid gap-0.5">
              <span>Description (optional)</span>
              <textarea
                aria-label="Description (optional)"
                rows={2}
                value={createDescription}
                onChange={(event) => setCreateDescription(event.target.value)}
                className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
              />
            </label>
            <label className="grid gap-0.5">
              <span>Goal (optional)</span>
              <textarea
                aria-label="Goal (optional)"
                rows={2}
                value={createGoal}
                onChange={(event) => setCreateGoal(event.target.value)}
                className="rounded-control border border-outline bg-background px-1.5 py-1 text-foreground"
              />
            </label>
            <p className="text-[10px] text-muted-foreground">Chart symbol: {activeSymbol}</p>
            {createError && (
              <p role="alert" className="text-[10px] text-red-500">
                {createError}
              </p>
            )}
            <div>
              <Button type="submit" size="sm" disabled={busy}>
                New lab account
              </Button>
            </div>
          </form>
        </div>
        <ExperimentsPanel baseUrl={baseUrl} />
      </div>
    );
  }

  const cost = detail?.account.costModel;
  const readOnly = detail?.account.status === "finished";
  const active = rows.filter((row) => row.account.status !== "finished");
  const history = rows.filter((row) => row.account.status === "finished");

  return (
    <div className="flex h-full min-h-0 text-xs">
      <ul aria-label="Lab accounts" className="w-64 shrink-0 overflow-y-auto border-r border-outline">
        {active.map((row) => (
          <li key={row.account.id}>
            <button
              type="button"
              onClick={() => setSelected(row.account.id)}
              className={cn(
                "flex w-full flex-col gap-0.5 border-b border-outline px-2 py-1.5 text-left hover:bg-accent/40",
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
          <li className="border-y border-outline bg-muted/30 px-2 py-1 text-[10px] uppercase text-muted-foreground">
            History
          </li>
        )}
        {history.map((row) => (
          <li key={row.account.id}>
            <button
              type="button"
              onClick={() => setSelected(row.account.id)}
              className={cn(
                "flex w-full flex-col gap-0.5 border-b border-outline px-2 py-1.5 text-left hover:bg-accent/40",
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
        <label className="mb-2 flex items-center gap-1 text-[10px] text-muted-foreground">
          <span>Lab account</span>
          <select
            aria-label="Lab account selector"
            value={selected ?? ""}
            onChange={(event) => setSelected(event.target.value)}
            className="min-w-0 flex-1 rounded-control border border-outline bg-background px-1.5 py-0.5 text-[10px] text-foreground"
          >
            {rows.map((row) => (
              <option key={row.account.id} value={row.account.id}>
                {row.account.label}
                {row.account.status === "finished" ? " (finished)" : ""}
              </option>
            ))}
          </select>
        </label>
        {compare.length > 0 && (
          <section aria-label="Equity compare" className="mb-2 rounded-control border border-outline p-2">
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
                  className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
                >
                  Finish
                </button>
              )}
              <button
                type="button"
                disabled={busy}
                onClick={() => setAction(action === "clone" ? null : "clone")}
                className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
              >
                Clone
              </button>
              <button
                type="button"
                onClick={() => void download("obsidian")}
                className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
              >
                Export markdown
              </button>
              <button
                type="button"
                onClick={() => void download("csv")}
                className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
              >
                Export CSV
              </button>
            </div>
            <form
              aria-label="Lab order ticket"
              className="mt-2 rounded-control border border-outline p-2"
              onSubmit={(event) => void placeLabOrder(event)}
            >
              <div className="flex flex-wrap items-end gap-1 text-[10px]">
                <label className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">Side</span>
                  <select
                    aria-label="Lab order side"
                    value={orderSide}
                    disabled={readOnly}
                    onChange={(event) => setOrderSide(event.target.value as "buy" | "sell")}
                    className="rounded-control border border-outline bg-background px-1 py-0.5"
                  >
                    <option value="buy">Buy</option>
                    <option value="sell">Sell</option>
                  </select>
                </label>
                <label className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">Type</span>
                  <select
                    aria-label="Lab order type"
                    value={orderKind}
                    disabled={readOnly}
                    onChange={(event) =>
                      setOrderKind(event.target.value as "market" | "limit" | "stop")
                    }
                    className="rounded-control border border-outline bg-background px-1 py-0.5"
                  >
                    <option value="market">Market</option>
                    <option value="limit">Limit</option>
                    <option value="stop">Stop</option>
                  </select>
                </label>
                <label className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">Lots</span>
                  <input
                    aria-label="Lab order lots"
                    value={orderLots}
                    disabled={readOnly}
                    onChange={(event) => setOrderLots(event.target.value)}
                    inputMode="decimal"
                    className="w-16 rounded-control border border-outline bg-background px-1 py-0.5"
                  />
                </label>
                {orderKind !== "market" && (
                  <label className="flex flex-col gap-0.5">
                    <span className="text-muted-foreground">Price</span>
                    <input
                      aria-label="Lab order price"
                      value={orderPrice}
                      disabled={readOnly}
                      onChange={(event) => setOrderPrice(event.target.value)}
                      inputMode="decimal"
                      className="w-20 rounded-control border border-outline bg-background px-1 py-0.5"
                    />
                  </label>
                )}
                <label className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">Stop</span>
                  <input
                    aria-label="Lab order stop"
                    value={orderStop}
                    disabled={readOnly}
                    onChange={(event) => setOrderStop(event.target.value)}
                    inputMode="decimal"
                    className="w-20 rounded-control border border-outline bg-background px-1 py-0.5"
                  />
                </label>
                <label className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">Take</span>
                  <input
                    aria-label="Lab order take"
                    value={orderTake}
                    disabled={readOnly}
                    onChange={(event) => setOrderTake(event.target.value)}
                    inputMode="decimal"
                    className="w-20 rounded-control border border-outline bg-background px-1 py-0.5"
                  />
                </label>
                <button
                  type="submit"
                  disabled={readOnly || busy}
                  className="rounded-control border border-outline px-2 py-1 hover:bg-accent/40 disabled:opacity-50"
                >
                  Place lab order
                </button>
                <span className="text-muted-foreground">Chart symbol: {activeSymbol}</span>
              </div>
              {actionError && (
                <p role="alert" className="mt-1 text-[10px] text-red-500">
                  {actionError}
                </p>
              )}
              {readOnly && (
                <p className="mt-1 text-[10px] text-muted-foreground">
                  This lab account is finished and read-only.
                </p>
              )}
            </form>
            {detail.account.status !== "finished" && selected && (
              <section aria-label="Lab replay" className="mt-2 rounded-control border border-outline">
                <ReplayTransport accountId={selected} lastBarDate={lastBarDate} />
              </section>
            )}
            {sessions.length > 0 && (
              <section
                aria-label="Replay sessions"
                className="mt-2 rounded-control border border-outline p-2 text-[10px]"
              >
                <h3 className="mb-1 text-[10px] uppercase text-muted-foreground">
                  Replay sessions
                </h3>
                <ul className="space-y-1">
                  {sessions.map((replay) => (
                    <li key={replay.id} className="flex flex-wrap items-center gap-2">
                      <span className="tabular-nums">{replay.sessionDate}</span>
                      <span className="text-muted-foreground">{replay.symbol}</span>
                      <span className="uppercase text-muted-foreground">{replay.status}</span>
                      <span className="text-muted-foreground">
                        {replay.tradeCount} trade{replay.tradeCount === 1 ? "" : "s"}
                      </span>
                      {replay.status === "active" && (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void endSession(replay.id)}
                          className="ml-auto rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
                        >
                          End session
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void discardSession(replay.id)}
                        className={cn(
                          "rounded-control border border-outline px-1.5 py-0.5 text-red-500 hover:bg-destructive/10",
                          replay.status !== "active" && "ml-auto",
                        )}
                      >
                        Discard session
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            <div className="mt-2 flex flex-wrap items-center gap-1 text-[10px]" aria-label="Account tags">
              {detail.account.tags.map((tag) => (
                <span
                  key={tag}
                  className="flex items-center gap-1 rounded-control bg-secondary px-1.5 py-0.5"
                >
                  {tag}
                  <button
                    type="button"
                    aria-label={`Remove tag ${tag}`}
                    onClick={() =>
                      void saveTags(detail.account.tags.filter((one) => one !== tag))
                    }
                    className="text-muted-foreground hover:text-foreground"
                  >
                    ×
                  </button>
                </span>
              ))}
              <input
                aria-label="Add account tag"
                value={tagDraft}
                onChange={(event) => setTagDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    addTag();
                  }
                }}
                placeholder="add tag"
                className="w-20 rounded-control border border-outline bg-background px-1 py-0.5"
              />
            </div>
            <section aria-label="Account notes" className="mt-2 text-[10px]">
              <div className="flex items-center gap-1">
                <input
                  aria-label="New account note"
                  value={newNote}
                  onChange={(event) => setNewNote(event.target.value)}
                  placeholder="write a dated note"
                  className="min-w-0 flex-1 rounded-control border border-outline bg-background px-1.5 py-0.5"
                />
                <button
                  type="button"
                  disabled={newNote.trim() === ""}
                  onClick={() => void addNote()}
                  className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40 disabled:opacity-50"
                >
                  Add note
                </button>
              </div>
              {(detail.notes ?? []).length > 0 && (
                <ul className="mt-1 space-y-1">
                  {(detail.notes ?? []).map((note) => (
                    <li key={note.id} className="rounded-control border border-outline p-1">
                      <div className="flex items-center gap-1 text-muted-foreground">
                        <span className="tabular-nums">
                          {new Date(note.ts * 1000).toISOString().slice(0, 10)}
                        </span>
                        <button
                          type="button"
                          onClick={() => {
                            setEditingNote(note.id);
                            setEditNoteBody(note.body);
                          }}
                          className="ml-auto hover:text-foreground"
                        >
                          Edit note
                        </button>
                        <button
                          type="button"
                          onClick={() => void removeNote(note)}
                          className="hover:text-red-500"
                        >
                          Delete note
                        </button>
                      </div>
                      {editingNote === note.id ? (
                        <div className="mt-1 flex items-center gap-1">
                          <input
                            aria-label="Edit account note"
                            value={editNoteBody}
                            onChange={(event) => setEditNoteBody(event.target.value)}
                            className="min-w-0 flex-1 rounded-control border border-outline bg-background px-1.5 py-0.5"
                          />
                          <button
                            type="button"
                            onClick={() => void saveNoteEdit(note)}
                            className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
                          >
                            Save note
                          </button>
                        </div>
                      ) : (
                        <p className="whitespace-pre-wrap text-foreground">{note.body}</p>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </section>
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
                  className="min-w-40 flex-1 rounded-control border border-outline bg-background px-1.5 py-0.5"
                />
                <button
                  type="submit"
                  disabled={busy || note.trim() === ""}
                  className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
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
                  className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-accent/40"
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
                  Profit factor{" "}
                  <span className="tabular-nums text-foreground">
                    {stats.profitFactor == null ? "—" : stats.profitFactor.toFixed(2)}
                  </span>
                </span>
                <span>
                  P&amp;L{" "}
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

            <table className="mt-2 w-full text-[10px]" aria-label="Orders">
              <caption className="text-left text-muted-foreground">Orders</caption>
              <thead>
                <tr className="text-muted-foreground">
                  <th className="text-left font-normal">Symbol</th>
                  <th className="text-left font-normal">Side</th>
                  <th className="text-left font-normal">Type</th>
                  <th className="text-right font-normal">Lots</th>
                  <th className="text-right font-normal">Price</th>
                  <th className="text-left font-normal">Status</th>
                </tr>
              </thead>
              <tbody>
                {(detail.orders ?? []).length === 0 ? (
                  <tr>
                    <td colSpan={6} className="text-muted-foreground">
                      No orders yet.
                    </td>
                  </tr>
                ) : (
                  (detail.orders ?? []).map((order: LabOrder) => (
                    <tr key={order.id}>
                      <td>{order.symbol}</td>
                      <td>{order.side}</td>
                      <td>{order.kind}</td>
                      <td className="text-right tabular-nums">{order.lots}</td>
                      <td className="text-right tabular-nums">{order.price ?? "—"}</td>
                      <td>{order.status}</td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>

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

            <table className="mt-2 w-full text-[10px]" aria-label="Lab history">
              <caption className="text-left text-muted-foreground">Trades</caption>
              <thead>
                <tr className="text-muted-foreground">
                  <th className="text-left font-normal">Opened</th>
                  <th className="text-left font-normal">Closed</th>
                  <th className="text-left font-normal">Symbol</th>
                  <th className="text-left font-normal">Side</th>
                  <th className="text-right font-normal">Lots</th>
                  <th className="text-right font-normal">Entry</th>
                  <th className="text-right font-normal">Exit</th>
                  <th className="text-right font-normal">R</th>
                  <th className="text-right font-normal">Money</th>
                  <th className="text-left font-normal">Session</th>
                  <th className="text-left font-normal">Tags</th>
                  <th className="text-left font-normal">Note</th>
                </tr>
              </thead>
              <tbody>
                {trades.length === 0 ? (
                  <tr>
                    <td colSpan={12} className="text-muted-foreground">
                      No trades yet.
                    </td>
                  </tr>
                ) : (
                  trades.map((trade) => (
                    <tr
                      key={trade.id}
                      tabIndex={0}
                      onClick={() => showTradeOnChart(trade)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter" || event.key === " ") {
                          event.preventDefault();
                          showTradeOnChart(trade);
                        }
                      }}
                      className="cursor-pointer hover:bg-accent/30 focus-visible:bg-accent/40 focus-visible:outline-none"
                    >
                      <td className="tabular-nums">
                        {new Date(trade.openedAt * 1000).toISOString().slice(0, 16).replace("T", " ")}
                      </td>
                      <td className="tabular-nums">
                        {trade.closedAt != null
                          ? new Date(trade.closedAt * 1000)
                              .toISOString()
                              .slice(0, 16)
                              .replace("T", " ")
                          : "—"}
                      </td>
                      <td>{trade.symbol}</td>
                      <td>{trade.side}</td>
                      <td className="text-right tabular-nums">{trade.lotsTotal}</td>
                      <td className="text-right tabular-nums">{trade.entryAvg}</td>
                      <td className="text-right tabular-nums">{trade.exitAvg ?? "—"}</td>
                      <td className="text-right tabular-nums">
                        {trade.rMultiple == null ? "—" : trade.rMultiple.toFixed(2)}
                      </td>
                      <td
                        className={cn(
                          "text-right tabular-nums",
                          trade.net >= 0 ? "text-emerald-500" : "text-red-500",
                        )}
                      >
                        {money(trade.net)}
                      </td>
                      <td className="max-w-32 truncate font-mono text-muted-foreground">
                        {trade.sessionId ?? "—"}
                      </td>
                      <td>
                        <span className="flex flex-wrap gap-1">
                          {(tradeDetails[trade.id]?.tags ?? trade.tags ?? []).map((tag) => (
                            <span
                              key={tag.id}
                              className="rounded-control bg-secondary px-1 text-[10px] text-secondary-foreground"
                              style={tag.color ? { color: tag.color } : undefined}
                            >
                              {tag.name}
                            </span>
                          ))}
                        </span>
                      </td>
                      <td className="max-w-40 truncate text-muted-foreground">
                        {tradeDetails[trade.id]?.note || "—"}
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

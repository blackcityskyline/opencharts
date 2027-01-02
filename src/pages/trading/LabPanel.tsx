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
import {
  lazy,
  Suspense,
  useEffect,
  useMemo,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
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
import { AlertsPanel } from "./AlertsPanel.tsx";
import type { AlertRow } from "./alerts-view.ts";
import { DrawingToolRail } from "./DrawingToolRail.tsx";
import { PanelResizeHandle } from "./PanelResizeHandle.tsx";
import {
  LAB_SIDEBAR_PANELS,
  useLabLayoutPrefs,
  type LabLayoutController,
  type LabSidebarPanelId,
} from "./lab-layout.ts";
import type { DrawingTool } from "./constants.ts";
import { useAuthStore, useTradingStore } from "../../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { uid } from "../../lib/uid.ts";
import { focusLabTrade } from "./lab-trade-chart.ts";
import { LAB_POSITION_REFRESH_EVENT } from "../../lib/lab-position-trade.ts";
import { Button } from "../../components/ui/button.tsx";

const CalendarPanel = lazy(() =>
  import("./CalendarPanel.tsx").then((module) => ({ default: module.CalendarPanel })),
);
const NewsFeed = lazy(() =>
  import("../../components/TradingPowerFeatures.tsx").then((module) => ({
    default: module.NewsFeed,
  })),
);

type LabBottomTab =
  | "positions"
  | "orders"
  | "history"
  | "news"
  | "sessions"
  | "statistics"
  | "experiments";

const LAB_BOTTOM_TABS: Array<{ id: LabBottomTab; label: string }> = [
  { id: "positions", label: "Positions" },
  { id: "orders", label: "Orders" },
  { id: "history", label: "History" },
  { id: "news", label: "News" },
  { id: "sessions", label: "Sessions" },
  { id: "statistics", label: "Statistics" },
  { id: "experiments", label: "Experiments" },
];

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

function LabWatchlist({ symbol }: { symbol: string }) {
  const symbols = useTradingStore((state) => state.symbols);
  const ticks = useTradingStore((state) => state.ticks);
  const setSelectedSymbol = useTradingStore((state) => state.setSelectedSymbol);
  const rows = symbols.filter((row) => row.isActive !== false).slice(0, 12);
  return (
    <div className="space-y-0.5">
      <h3 className="px-2 pb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Watchlist
      </h3>
      {rows.length === 0 ? (
        <p className="px-2 py-1 text-[11px] text-muted-foreground">No symbols loaded.</p>
      ) : (
        rows.map((row) => {
          const tick = ticks[row.name];
          const price = tick ? (tick.bid + tick.ask) / 2 : null;
          return (
            <button
              key={row.name}
              type="button"
              onClick={() => setSelectedSymbol(row.name)}
              className={cn(
                "flex w-full items-center justify-between gap-2 rounded-control px-2 py-1 text-left text-[11px] hover:bg-secondary",
                row.name === symbol && "bg-secondary/70 text-foreground",
              )}
            >
              <span className="truncate font-medium">{row.name}</span>
              <span className="shrink-0 font-mono tabular-nums text-muted-foreground">
                {price == null ? "—" : price.toFixed(row.tickSize && row.tickSize < 0.01 ? 5 : 2)}
              </span>
            </button>
          );
        })
      )}
    </div>
  );
}

export function LabPanel({
  baseUrl = ocdBaseUrl(),
  symbol,
  lastBarDate,
  historyStartDate,
  historyEndDate,
  onSelectedChange,
  chart,
  layout: layoutProp,
  drawingTool = "none",
  onDrawingTool,
  alerts = [],
  onEditAlert,
  onDeleteAlert,
  onUndoAlert,
  onOpenAlertSettings,
}: {
  baseUrl?: string;
  symbol?: string;
  lastBarDate?: string;
  historyStartDate?: string;
  historyEndDate?: string;
  onSelectedChange?: (id: string | null) => void;
  /** 81.1: the chart grid rendered inside the Lab frame's stage. */
  chart?: ReactNode;
  /** Per-viewer layout; TradingPage passes the shared one so the top bar menu agrees. */
  layout?: LabLayoutController;
  drawingTool?: DrawingTool;
  onDrawingTool?: (tool: DrawingTool) => void;
  alerts?: AlertRow[];
  onEditAlert?: (row: AlertRow) => void;
  onDeleteAlert?: (row: AlertRow) => void;
  onUndoAlert?: (row: AlertRow) => void;
  onOpenAlertSettings?: () => void;
}) {
  const internalLayout = useLabLayoutPrefs();
  const layout = layoutProp ?? internalLayout;
  const [bottomTab, setBottomTab] = useState<LabBottomTab>("positions");
  const [manageOpen, setManageOpen] = useState(false);
  const [newAccountOpen, setNewAccountOpen] = useState(false);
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
  useEffect(() => {
    const openAlerts = () => layout.showPanel("alerts");
    window.addEventListener("oc-lab-open-alerts", openAlerts);
    return () => window.removeEventListener("oc-lab-open-alerts", openAlerts);
  }, [layout]);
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

  const cost = detail?.account.costModel;
  const readOnly = detail?.account.status === "finished";
  const accountRows = rows ?? [];
  const activeAccounts = accountRows.filter((row) => row.account.status !== "finished");
  const historyAccounts = accountRows.filter((row) => row.account.status === "finished");
  const showReplay = Boolean(selected && detail && detail.account.status !== "finished");

  const createAccountForm = (onDone?: () => void) => (
    <form
      aria-label="New lab account"
      className="grid w-full gap-2 rounded-panel border border-outline bg-card p-3 text-left text-xs"
      onSubmit={(event) => {
        void createFirstAccount(event).then(() => onDone?.());
      }}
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
  );

  const orderTicket = (
    <form
      aria-label="Lab order ticket"
      className="grid gap-2 text-[11px]"
      onSubmit={(event) => void placeLabOrder(event)}
    >
      <div className="grid grid-cols-2 gap-1.5">
        <label className="grid gap-0.5">
          <span className="text-muted-foreground">Side</span>
          <select
            aria-label="Lab order side"
            value={orderSide}
            disabled={readOnly}
            onChange={(event) => setOrderSide(event.target.value as "buy" | "sell")}
            className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
          >
            <option value="buy">Buy</option>
            <option value="sell">Sell</option>
          </select>
        </label>
        <label className="grid gap-0.5">
          <span className="text-muted-foreground">Type</span>
          <select
            aria-label="Lab order type"
            value={orderKind}
            disabled={readOnly}
            onChange={(event) =>
              setOrderKind(event.target.value as "market" | "limit" | "stop")
            }
            className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
          >
            <option value="market">Market</option>
            <option value="limit">Limit</option>
            <option value="stop">Stop</option>
          </select>
        </label>
      </div>
      <div className="grid grid-cols-2 gap-1.5">
        <label className="grid gap-0.5">
          <span className="text-muted-foreground">Lots</span>
          <input
            aria-label="Lab order lots"
            value={orderLots}
            disabled={readOnly}
            onChange={(event) => setOrderLots(event.target.value)}
            inputMode="decimal"
            className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
          />
        </label>
        {orderKind !== "market" && (
          <label className="grid gap-0.5">
            <span className="text-muted-foreground">Price</span>
            <input
              aria-label="Lab order price"
              value={orderPrice}
              disabled={readOnly}
              onChange={(event) => setOrderPrice(event.target.value)}
              inputMode="decimal"
              className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
            />
          </label>
        )}
      </div>
      <div className="grid grid-cols-2 gap-1.5">
        <label className="grid gap-0.5">
          <span className="text-muted-foreground">Stop</span>
          <input
            aria-label="Lab order stop"
            value={orderStop}
            disabled={readOnly}
            onChange={(event) => setOrderStop(event.target.value)}
            inputMode="decimal"
            className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
          />
        </label>
        <label className="grid gap-0.5">
          <span className="text-muted-foreground">Take</span>
          <input
            aria-label="Lab order take"
            value={orderTake}
            disabled={readOnly}
            onChange={(event) => setOrderTake(event.target.value)}
            inputMode="decimal"
            className="min-w-0 rounded-control border border-outline bg-background px-1 py-0.5"
          />
        </label>
      </div>
      <button
        type="submit"
        disabled={readOnly || busy}
        className="rounded-control border border-outline px-2 py-1 hover:bg-secondary disabled:opacity-50"
      >
        Place lab order
      </button>
      <span className="truncate text-muted-foreground">Chart symbol: {activeSymbol}</span>
      {actionError && (
        <p role="alert" className="text-[10px] text-red-500">
          {actionError}
        </p>
      )}
      {readOnly && (
        <p className="text-[10px] text-muted-foreground">
          This lab account is finished and read-only.
        </p>
      )}
    </form>
  );

  const notesPanel = (includeActions = false) =>
    detail ? (
      <div className="grid gap-2 text-[11px]">
      <div className="flex flex-wrap items-center gap-1" aria-label="Account tags">
        {detail.account.tags.map((tag) => (
          <span
            key={tag}
            className="flex items-center gap-1 rounded-pill bg-secondary px-1.5 py-0.5"
          >
            {tag}
            <button
              type="button"
              aria-label={`Remove tag ${tag}`}
              onClick={() => void saveTags(detail.account.tags.filter((one) => one !== tag))}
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
      <section aria-label="Account notes" className="grid gap-1 text-[11px]">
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
            className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary disabled:opacity-50"
          >
            Add note
          </button>
        </div>
        {(detail.notes ?? []).length > 0 && (
          <ul className="grid gap-1">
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
                      className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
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
      {includeActions && action === "finish" && (
        <form
          aria-label="Finish account"
          className="flex flex-wrap items-center gap-1 text-[10px]"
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
            className="min-w-0 flex-1 rounded-control border border-outline bg-background px-1.5 py-0.5"
          />
          <button
            type="submit"
            disabled={busy || note.trim() === ""}
            className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
          >
            Finish
          </button>
        </form>
      )}
      {includeActions && action === "clone" && (
        <form
          aria-label="Clone account"
          className="flex flex-wrap items-center gap-2 text-[10px]"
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
            className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
          >
            Clone
          </button>
        </form>
      )}
    </div>
  ) : null;

  const panelContent = (id: LabSidebarPanelId) => {
    if (id === "order") return orderTicket;
    if (id === "alerts") {
      return (
        <AlertsPanel
          alerts={alerts}
          onEdit={(row) => onEditAlert?.(row)}
          onDelete={(row) => onDeleteAlert?.(row)}
          onUndo={(row) => onUndoAlert?.(row)}
          onOpenSettings={() => onOpenAlertSettings?.()}
        />
      );
    }
    if (id === "notes") {
      return detail ? (
        notesPanel()
      ) : (
        <p className="text-[11px] text-muted-foreground">Pick a lab account to write notes.</p>
      );
    }
    if (id === "watchlist") return <LabWatchlist symbol={activeSymbol} />;
    return (
      <div className="grid gap-1">
        <h3 className="text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
          Economic calendar
        </h3>
        <Suspense fallback={<p className="text-[11px] text-muted-foreground">Loading…</p>}>
          <CalendarPanel symbol={activeSymbol} />
        </Suspense>
      </div>
    );
  };

  const summary = detail ? (
    <div
      data-testid="lab-summary"
      className="flex flex-wrap items-center gap-x-3 gap-y-0.5 border-b border-outline px-2 py-1 text-[10px] text-muted-foreground tabular-nums"
    >
      <span>
        Balance <b className="font-medium text-foreground">{money(detail.balance)}</b>
      </span>
      <span>
        Equity <b className="font-medium text-foreground">{money(detail.equity)}</b>
      </span>
      <span>
        P&amp;L{" "}
        <b
          className={cn(
            "font-medium",
            (stats?.net ?? 0) >= 0 ? "text-emerald-500" : "text-red-500",
          )}
        >
          {money(stats?.net ?? null)}
        </b>
      </span>
      <span>
        Trades <b className="font-medium text-foreground">{stats?.count ?? 0}</b>
      </span>
      <span>
        Win rate{" "}
        <b className="font-medium text-foreground">
          {stats ? percent(stats.winRate) : "—"}
        </b>
      </span>
      <span>
        Avg R{" "}
        <b className="font-medium text-foreground">
          {stats ? stats.avgR.toFixed(2) : "—"}
        </b>
      </span>
    </div>
  ) : null;

  const bottomContent = (() => {
    if (bottomTab === "positions") {
      return (
        <table className="w-full text-[11px]" aria-label="Open positions">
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
            {(detail?.positions ?? []).length === 0 ? (
              <tr>
                <td colSpan={4} className="text-muted-foreground">
                  No open positions.
                </td>
              </tr>
            ) : (
              (detail?.positions ?? []).map((position) => (
                <tr key={position.id}>
                  <td>{position.symbol}</td>
                  <td>{position.side}</td>
                  <td className="text-right tabular-nums">{position.lots}</td>
                  <td className="text-right tabular-nums">{position.entry}</td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      );
    }
    if (bottomTab === "orders") {
      return (
        <table className="w-full text-[11px]" aria-label="Orders">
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
            {(detail?.orders ?? []).length === 0 ? (
              <tr>
                <td colSpan={6} className="text-muted-foreground">
                  No orders yet.
                </td>
              </tr>
            ) : (
              (detail?.orders ?? []).map((order: LabOrder) => (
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
      );
    }
    if (bottomTab === "history") {
      return (
        <table className="w-full text-[11px]" aria-label="Lab history">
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
                  className="cursor-pointer hover:bg-secondary focus-visible:bg-secondary focus-visible:outline-none"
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
                          className="rounded-pill bg-secondary px-1 text-[10px] text-secondary-foreground"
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
      );
    }
    if (bottomTab === "news") {
      return (
        <Suspense fallback={<p className="p-2 text-[11px] text-muted-foreground">Loading news…</p>}>
          <NewsFeed symbol={activeSymbol} />
        </Suspense>
      );
    }
    if (bottomTab === "sessions") {
      if (sessions.length === 0) {
        return <p className="p-2 text-[11px] text-muted-foreground">No replay sessions yet.</p>;
      }
      return (
        <section aria-label="Replay sessions" className="grid gap-1 p-2 text-[11px]">
          <h3 className="text-[10px] uppercase text-muted-foreground">Replay sessions</h3>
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
                    className="ml-auto rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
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
      );
    }
    if (bottomTab === "statistics") {
      return (
        <div className="grid gap-2 p-2 text-[11px]">
          {stats && (
            <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-muted-foreground">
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
          <div className="flex flex-wrap gap-x-7 gap-y-0.5">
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
          {detail && (
            <svg
              aria-label="Equity curve"
              viewBox={`0 0 ${compared.width} ${compared.height}`}
              className="h-16 w-full"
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
          )}
          {cost && (
            <p data-cost-features className="text-[10px] text-muted-foreground">
              spread {cost.spread === "archive" ? "from the archive" : `${cost.spreadPips} pips`}
              {" · "}commission {cost.commissionPerLot.toFixed(2)}/lot
              {" · "}slippage {cost.slippagePips} pips
              {" · "}
              <span data-swap-note>
                {!cost.swap
                  ? "swap off"
                  : (cost.swapLong ?? 0) !== 0 || (cost.swapShort ?? 0) !== 0
                    ? "swap charged"
                    : "swap: not charged"}
              </span>
              {" · "}conversion: live cross
              {detail && detail.account.leverage > 0
                ? ` · margin: ${detail.account.leverage}x`
                : " · margin not modelled"}
              {detail?.unpriced && detail.unpriced.length > 0 ? (
                <span data-unpriced className="text-amber-500">
                  {" · "}unpriced: {detail.unpriced.join(", ")}
                </span>
              ) : null}
            </p>
          )}
        </div>
      );
    }
    return <ExperimentsPanel baseUrl={baseUrl} />;
  })();

  const replayBar = showReplay && selected ? (
    <ReplayTransport
      accountId={selected}
      lastBarDate={lastBarDate}
      historyStartDate={historyStartDate}
      historyEndDate={historyEndDate}
      pinned={layout.replayPinned}
      floating={!layout.replayPinned}
      onTogglePinned={() => layout.setReplayPinned(!layout.replayPinned)}
    />
  ) : null;

  const rail = (
    <DrawingToolRail
      drawingTool={drawingTool}
      onDrawingTool={(tool) => onDrawingTool?.(tool)}
      pinned={layout.railPinned}
      onTogglePinned={() => layout.setRailPinned(!layout.railPinned)}
    />
  );

  return (
    <div className="flex h-full min-h-0 min-w-0" data-testid="lab-workspace">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="flex min-h-0 min-w-0 flex-1">
          {layout.railPinned && (
            <div
              data-testid="lab-rail-docked"
              className="flex w-10 shrink-0 flex-col items-center border-r border-outline bg-card py-1"
            >
              {rail}
            </div>
          )}
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">
            <div className="relative flex min-h-0 flex-1 flex-col">
              <div className="relative min-h-0 min-w-0 flex-1">
                {chart ?? <div className="h-full w-full bg-background" />}
                {!layout.railPinned && rail}
                {replayBar && !layout.replayPinned && (
                  <div className="pointer-events-none absolute inset-x-0 bottom-3 z-30 flex justify-center">
                    <div className="pointer-events-auto w-[min(760px,92%)]">
                      <section aria-label="Lab replay">{replayBar}</section>
                    </div>
                  </div>
                )}
              </div>
              {replayBar && layout.replayPinned && (
                <section aria-label="Lab replay" className="shrink-0 border-t border-outline">
                  {replayBar}
                </section>
              )}
            </div>
            <PanelResizeHandle
              axis="y"
              label="Resize lab bottom panel"
              value={layout.bottomHeight}
              min={0}
              max={380}
              onChange={layout.setBottomHeight}
              onCommit={layout.commitBottomHeight}
              onReset={layout.toggleBottom}
              className="h-1.5 shrink-0"
            />
            <div
              data-testid="lab-bottom-panel"
              data-collapsed={layout.bottomHeight === 0 ? "true" : "false"}
              className="flex shrink-0 flex-col overflow-hidden border-t border-outline bg-card"
              style={{ height: layout.bottomHeight === 0 ? 32 : layout.bottomHeight }}
            >
              <div
                role="tablist"
                aria-label="Lab bottom tabs"
                className="flex shrink-0 items-center gap-0.5 border-b border-outline px-1 py-0.5"
              >
                {LAB_BOTTOM_TABS.map((tab) => (
                  <button
                    key={tab.id}
                    type="button"
                    role="tab"
                    aria-selected={bottomTab === tab.id}
                    onClick={() => {
                      setBottomTab(tab.id);
                      if (layout.bottomHeight === 0) layout.commitBottomHeight(200);
                    }}
                    className={cn(
                      "rounded-control px-2 py-1 text-[11px] transition-colors",
                      bottomTab === tab.id
                        ? "bg-secondary text-foreground"
                        : "text-muted-foreground hover:bg-secondary/60 hover:text-foreground",
                    )}
                  >
                    {tab.label}
                  </button>
                ))}
              </div>
              {layout.bottomHeight > 0 && (
                <>
                  {summary}
                  <div className="min-h-0 flex-1 overflow-auto">{bottomContent}</div>
                </>
              )}
            </div>
          </div>
          <PanelResizeHandle
            axis="x"
            label="Resize lab sidebar"
            value={layout.sidebarWidth}
            min={0}
            max={460}
            onChange={layout.setSidebarWidth}
            onCommit={layout.commitSidebarWidth}
            onReset={layout.toggleSidebar}
            className="w-1.5 shrink-0"
          />
          {layout.sidebarWidth > 0 && (
            <aside
              data-testid="lab-sidebar"
              style={{ width: layout.sidebarWidth }}
              className="flex min-h-0 shrink-0 flex-col overflow-hidden border-l border-outline bg-card"
            >
              <div className="grid shrink-0 gap-1.5 border-b border-outline p-2">
                {accountRows.length > 0 ? (
                  <select
                    aria-label="Lab account selector"
                    value={selected ?? ""}
                    onChange={(event) => setSelected(event.target.value)}
                    className="min-w-0 rounded-control border border-outline bg-background px-2 py-1 text-[11px] text-foreground"
                  >
                    {accountRows.map((row) => (
                      <option key={row.account.id} value={row.account.id}>
                        {row.account.label}
                        {row.account.status === "finished" ? " (finished)" : ""}
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="text-[11px] font-medium text-muted-foreground">Lab</span>
                )}
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => setNewAccountOpen(true)}
                    className="min-w-0 flex-1 truncate rounded-control border border-outline px-1.5 py-0.5 text-[10px] hover:bg-secondary"
                  >
                    New lab account…
                  </button>
                  <button
                    type="button"
                    onClick={() => setManageOpen(true)}
                    className="min-w-0 flex-1 truncate rounded-control border border-outline px-1.5 py-0.5 text-[10px] hover:bg-secondary"
                  >
                    Manage accounts…
                  </button>
                </div>
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto">
                {error ? (
                  <p role="alert" className="p-3 text-xs text-red-500">
                    {error}
                  </p>
                ) : rows === null ? (
                  <p className="p-3 text-xs text-muted-foreground">Loading the lab…</p>
                ) : accountRows.length === 0 ? (
                  <div className="grid gap-2 p-2 text-xs text-muted-foreground">
                    <p>No lab accounts yet.</p>
                    {createAccountForm()}
                    <ExperimentsPanel baseUrl={baseUrl} />
                  </div>
                ) : (
                  layout.panelOrder
                    .filter((id) => layout.visiblePanels.includes(id))
                    .map((id) => (
                      <section
                        key={id}
                        data-lab-panel={id}
                        className="border-b border-outline p-2 last:border-b-0"
                      >
                        <h3 className="mb-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
                          {LAB_SIDEBAR_PANELS.find((panel) => panel.id === id)?.label ?? id}
                        </h3>
                        {panelContent(id)}
                      </section>
                    ))
                )}
              </div>
            </aside>
          )}
        </div>
      </div>

      {newAccountOpen && (
        <div
          role="dialog"
          aria-label="New lab account"
          className="fixed inset-0 z-[80] flex items-start justify-center bg-background/80 p-6 backdrop-blur-sm"
        >
          <div className="relative max-h-[85vh] w-full max-w-md overflow-y-auto rounded-panel border border-outline bg-card p-3 shadow-2xl">
            <button
              type="button"
              aria-label="Close new account"
              onClick={() => setNewAccountOpen(false)}
              className="absolute right-2 top-2 rounded-control border border-outline px-1.5 py-0.5 text-[10px] hover:bg-secondary"
            >
              Close
            </button>
            {createAccountForm(() => setNewAccountOpen(false))}
          </div>
        </div>
      )}

      {manageOpen && (
        <div
          role="dialog"
          aria-label="Manage lab accounts"
          className="fixed inset-0 z-[80] flex items-start justify-center bg-background/80 p-6 backdrop-blur-sm"
        >
          <div className="relative max-h-[85vh] w-full max-w-3xl overflow-y-auto rounded-panel border border-outline bg-card p-3 text-xs shadow-2xl">
            <button
              type="button"
              aria-label="Close account manager"
              onClick={() => setManageOpen(false)}
              className="absolute right-2 top-2 rounded-control border border-outline px-1.5 py-0.5 text-[10px] hover:bg-secondary"
            >
              Close
            </button>
            <div className="grid gap-3 md:grid-cols-[220px_1fr]">
              <div className="min-w-0">
                <h2 className="mb-2 text-sm font-semibold">Manage accounts</h2>
                <ul aria-label="Lab accounts" className="grid gap-1">
                  {activeAccounts.map((row) => (
                    <li key={row.account.id}>
                      <button
                        type="button"
                        onClick={() => setSelected(row.account.id)}
                        className={cn(
                          "flex w-full flex-col gap-0.5 rounded-control border border-outline px-2 py-1.5 text-left hover:bg-secondary",
                          selected === row.account.id && "bg-secondary/70",
                        )}
                      >
                        <span className="flex items-center gap-1">
                          <span className="truncate text-foreground">{row.account.label}</span>
                          <span
                            className={cn(
                              "ml-auto text-[10px] uppercase",
                              statusClass(row.account.status),
                            )}
                          >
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
                  {historyAccounts.length > 0 && (
                    <li className="border-y border-outline bg-muted/30 px-2 py-1 text-[10px] uppercase text-muted-foreground">
                      History
                    </li>
                  )}
                  {historyAccounts.map((row) => (
                    <li key={row.account.id}>
                      <button
                        type="button"
                        onClick={() => setSelected(row.account.id)}
                        className={cn(
                          "flex w-full flex-col gap-0.5 rounded-control border border-outline px-2 py-1.5 text-left hover:bg-secondary",
                          selected === row.account.id && "bg-secondary/70",
                        )}
                      >
                        <span className="flex items-center gap-1">
                          <span className="truncate text-foreground">{row.account.label}</span>
                          <span className="ml-auto text-[10px] uppercase text-muted-foreground">
                            finished
                          </span>
                        </span>
                        <span className="flex items-center gap-2 text-[10px] text-muted-foreground tabular-nums">
                          <span>{money(row.equity)}</span>
                          <span>DD {money(-row.drawdown)}</span>
                        </span>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
              <div className="min-w-0">
                {detail === null ? (
                  <p className="text-muted-foreground">Pick an account.</p>
                ) : (
                  <>
                    <header className="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
                      <span className="text-sm text-foreground">{detail.account.label}</span>
                      <span
                        className={cn("text-[10px] uppercase", statusClass(detail.account.status))}
                      >
                        {detail.account.status}
                      </span>
                      <span className="text-[10px] text-muted-foreground">{detail.account.kind}</span>
                      <span className="ml-auto tabular-nums">
                        {money(detail.equity)} · DD {money(detail.drawdown)}
                      </span>
                    </header>
                    {detail.account.description && (
                      <p className="mt-1 text-[11px] text-muted-foreground">
                        {detail.account.description}
                      </p>
                    )}
                    {detail.account.goal && (
                      <p className="mt-1 text-[11px] text-muted-foreground">{detail.account.goal}</p>
                    )}
                    <div className="mt-2 flex flex-wrap items-center gap-1 text-[10px]">
                      {detail.account.status !== "finished" && (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => setAction(action === "finish" ? null : "finish")}
                          className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
                        >
                          Finish
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => setAction(action === "clone" ? null : "clone")}
                        className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
                      >
                        Clone
                      </button>
                      <button
                        type="button"
                        onClick={() => void download("obsidian")}
                        className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
                      >
                        Export markdown
                      </button>
                      <button
                        type="button"
                        onClick={() => void download("csv")}
                        className="rounded-control border border-outline px-1.5 py-0.5 hover:bg-secondary"
                      >
                        Export CSV
                      </button>
                    </div>
                    {notesPanel(true)}
                    {compare.length > 0 && (
                      <section
                        aria-label="Equity compare"
                        className="mt-2 rounded-control border border-outline p-2"
                      >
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
                  </>
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

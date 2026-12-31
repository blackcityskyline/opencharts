/**
 * The client side of trading (docs/ROADMAP.md → 44.4).
 *
 * Plain data and callbacks, no React: the components subscribe and render what
 * this holds. The server is the only source of truth. A `trade` event on `/ws`
 * says *that* something happened, not what the position looks like now, so an
 * event updates the few fields it proves and marks the row unconfirmed; a
 * resync — on connect, after an event and after every reconnect — replaces it
 * with what the server actually holds. Optimistic rows are never confirmed.
 */

import { safeStorage } from "./safe-storage.ts";
import { websocketUrl } from "../ocd/sync.ts";
import type { TradePlan } from "./trade-plan.ts";

const SELECTION_KEY = "oc_trading_selection";
const RECONNECT_MS = 3_000;
/** One resync per burst of events: a partial close emits several. */
const RESYNC_MS = 250;
/** Fallback read while no broker event arrives and the tab is visible. */
const POLL_MS = 2_500;

export interface TradingAccount {
  id: string;
  label: string;
  platform: string;
  mode: string;
  groupName: string;
  tags: string[];
  tradingEnabled: boolean;
  /** 77.1: connected, disabled, unlinked or unavailable. */
  status?: string;
  statusReason?: string;
}

export interface TradingPosition {
  id: string;
  accountId: string;
  symbol: string;
  side: string;
  lots: number;
  entry: number;
  stop: number | null;
  take: number | null;
  openedAt: number;
  /** False until a resync has read this row back from the server. */
  confirmed: boolean;
}

export interface TradingOrder {
  id: string;
  accountId: string;
  symbol: string;
  side: string;
  kind: string;
  lots: number;
  price: number | null;
  stop: number | null;
  take: number | null;
  status: string;
  confirmed: boolean;
}

export interface TradingBalance {
  balance: number;
  equity: number;
  marginUsed: number;
  freeMargin: number;
  confirmed: boolean;
}

/** A trade the 35.4 manager is running (44.9 reads it for the panel badge). */
export interface ManagedTrade {
  tradeId: string;
  positionId: string;
  accountId: string;
  symbol: string;
  side: string;
  entry: number;
  stop: number;
  initialLots: number;
  openLots: number;
  done: boolean;
  plan: TradePlan | null;
}

export interface TradingState {
  accounts: TradingAccount[];
  /** Account ids: one, a group's worth, or an arbitrary several. */
  selected: string[];
  positions: Record<string, TradingPosition[]>;
  orders: Record<string, TradingOrder[]>;
  balances: Record<string, TradingBalance>;
  managed: Record<string, ManagedTrade[]>;
  connected: boolean;
  lastSync: number | null;
  error: string | null;
  /** Per-account resync failures; one failing account never hides another. */
  accountErrors?: Record<string, string>;
}

type Json = Record<string, unknown>;

function number(value: unknown, fallback = 0): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function nullable(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function text(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

const BROKER_STATUSES = new Set(["connected", "disabled", "unlinked", "unavailable"]);

function accountOf(row: Json): TradingAccount {
  // `/api/accounts` carries the lab `status` (active/finished); broker
  // connection status comes from `/api/trading/state`.
  const rawStatus = text(row.status);
  const status = BROKER_STATUSES.has(rawStatus) ? rawStatus : "connected";
  return {
    id: text(row.id),
    label: text(row.label),
    platform: text(row.platform),
    mode: text(row.mode),
    groupName: text(row.groupName ?? row.group_name),
    tags: Array.isArray(row.tags) ? row.tags.filter((tag): tag is string => typeof tag === "string") : [],
    tradingEnabled: (row.tradingEnabled ?? row.trading_enabled) === true,
    status,
    statusReason: BROKER_STATUSES.has(rawStatus) ? text(row.statusReason ?? row.status_reason) : "",
  };
}

function positionOf(row: Json, accountId: string): TradingPosition {
  return {
    id: text(row.id),
    accountId,
    symbol: text(row.symbol),
    side: text(row.side),
    lots: number(row.lots),
    entry: number(row.entry),
    stop: nullable(row.stop),
    take: nullable(row.take),
    openedAt: number(row.opened_at),
    confirmed: true,
  };
}

function orderOf(row: Json, accountId: string): TradingOrder {
  return {
    id: text(row.id),
    accountId,
    symbol: text(row.symbol),
    side: text(row.side),
    kind: text(row.kind),
    lots: number(row.lots),
    price: nullable(row.price),
    stop: nullable(row.stop),
    take: nullable(row.take),
    status: text(row.status),
    confirmed: true,
  };
}

function balanceOf(row: Json): TradingBalance {
  return {
    balance: number(row.balance),
    equity: number(row.equity),
    marginUsed: number(row.margin_used),
    freeMargin: number(row.free_margin),
    confirmed: true,
  };
}

function managedOf(row: Json): ManagedTrade | null {
  const positionId = text(row.positionId);
  if (!positionId) return null;
  return {
    tradeId: text(row.tradeId),
    positionId,
    accountId: text(row.accountId),
    symbol: text(row.symbol),
    side: text(row.side),
    entry: number(row.entry),
    stop: number(row.stop),
    initialLots: number(row.initialLots),
    openLots: number(row.openLots),
    done: row.done === true,
    plan: (row.plan ?? null) as TradePlan | null,
  };
}

function loadSelection(): string[] {
  const stored = safeStorage.getJSON<string[]>(SELECTION_KEY, []);
  return Array.isArray(stored) ? stored.filter((id) => typeof id === "string") : [];
}

export interface TradingStore {
  getState: () => TradingState;
  subscribe: (listener: () => void) => () => void;
  /** Load the accounts, connect the socket and fill the selected accounts. */
  start: () => Promise<void>;
  stop: () => void;
  /** Accounts again (after a create or a rename), then a resync. */
  refresh: () => Promise<void>;
  select: (ids: string[]) => void;
  selectGroup: (groupName: string) => void;
  /** Read positions, orders and balances back from the server. */
  resync: () => Promise<void>;
}

export function createTradingStore(baseUrl = ""): TradingStore {
  let state: TradingState = {
    accounts: [],
    selected: loadSelection(),
    positions: {},
    orders: {},
    balances: {},
    managed: {},
    connected: false,
    lastSync: null,
    error: null,
    accountErrors: {},
  };
  const listeners = new Set<() => void>();
  let socket: WebSocket | null = null;
  let stopped = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let pendingResync: ReturnType<typeof setTimeout> | undefined;
  let poll: ReturnType<typeof setInterval> | undefined;
  let watching = false;

  function set(patch: Partial<TradingState>): void {
    state = { ...state, ...patch };
    for (const listener of [...listeners]) listener();
  }

  function url(path: string): string {
    return `${baseUrl.replace(/\/+$/, "")}/api${path}`;
  }

  async function call<T>(path: string, init: RequestInit = {}): Promise<T> {
    const response = await fetch(url(path), {
      credentials: "include",
      headers: init.body ? { "content-type": "application/json" } : undefined,
      ...init,
    });
    const payload = (await response.json().catch(() => null)) as
      | (T & { error?: { message?: string } })
      | null;
    if (!response.ok) {
      throw new Error(payload?.error?.message ?? `Request failed (${response.status})`);
    }
    return payload as T;
  }

  function isOcdBuild(): boolean {
    return import.meta.env.VITE_OCD === "1";
  }

  async function loadAccounts(): Promise<TradingAccount[]> {
    const rows = await call<Json[]>("/accounts");
    let accounts = Array.isArray(rows) ? rows.map(accountOf) : [];
    // 77.1: the Terminal's selector lists broker accounts only. The public
    // demo build keeps every account it has.
    if (isOcdBuild()) {
      accounts = accounts.filter((account) => account.platform !== "paper");
      const trading = await call<{ accounts?: Json[] }>("/trading/state").catch(() => ({
        accounts: [] as Json[],
      }));
      const statusById = new Map(
        (trading.accounts ?? []).map((row) => [
          text(row.id),
          { status: text(row.status, "connected"), statusReason: text(row.statusReason) },
        ]),
      );
      accounts = accounts.map((account) => {
        const status = statusById.get(account.id);
        return status ? { ...account, ...status } : account;
      });
    }
    return accounts;
  }

  type SyncResult =
    | { id: string; error: string }
    | { id: string; positions: TradingPosition[]; orders: TradingOrder[]; balance: TradingBalance };

  async function resync(): Promise<void> {
    const selected = state.selected;
    if (selected.length === 0) return;
    const results: SyncResult[] = await Promise.all(
      selected.map(async (id): Promise<SyncResult> => {
        const header = { "x-ocd-account": id };
        try {
          const [positions, orders, balance] = await Promise.all([
            call<{ positions: Json[] }>(`/trading/accounts/${encodeURIComponent(id)}/positions`, {
              headers: header,
            }),
            call<{ orders: Json[] }>(`/trading/accounts/${encodeURIComponent(id)}/orders`, {
              headers: header,
            }),
            call<{ balance: Json }>(`/trading/accounts/${encodeURIComponent(id)}/balance`, {
              headers: header,
            }),
          ]);
          return {
            id,
            positions: (positions.positions ?? []).map((row) => positionOf(row, id)),
            orders: (orders.orders ?? []).map((row) => orderOf(row, id)),
            balance: balanceOf(balance.balance ?? {}),
          };
        } catch (error) {
          return { id, error: error instanceof Error ? error.message : String(error) };
        }
      }),
    );
    // A terminal without the manager route still shows positions.
    const managerRows = await call<{ trades: Json[] }>("/trading/manager").catch(() => ({
      trades: [] as Json[],
    }));
    // A selection change may have landed while the requests were in flight;
    // the newest selection wins, so drop accounts nobody is looking at.
    const still = new Set(state.selected);
    const positions = { ...state.positions };
    const orders = { ...state.orders };
    const balances = { ...state.balances };
    const accountErrors = { ...state.accountErrors };
    const failures: string[] = [];
    for (const result of results) {
      if (!still.has(result.id)) continue;
      if ("error" in result) {
        accountErrors[result.id] = result.error;
        failures.push(result.error);
        continue;
      }
      delete accountErrors[result.id];
      positions[result.id] = result.positions;
      orders[result.id] = result.orders;
      balances[result.id] = result.balance;
    }
    for (const id of Object.keys(positions)) if (!still.has(id)) delete positions[id];
    for (const id of Object.keys(orders)) if (!still.has(id)) delete orders[id];
    for (const id of Object.keys(balances)) if (!still.has(id)) delete balances[id];
    for (const id of Object.keys(accountErrors)) if (!still.has(id)) delete accountErrors[id];
    const managed: Record<string, ManagedTrade[]> = {};
    for (const row of managerRows.trades ?? []) {
      const trade = managedOf(row);
      if (!trade || !still.has(trade.accountId)) continue;
      (managed[trade.accountId] ??= []).push(trade);
    }
    set({
      positions,
      orders,
      balances,
      managed,
      accountErrors,
      lastSync: Date.now(),
      error: failures.length > 0 && failures.length === results.length ? failures[0]! : null,
    });
  }

  function startPolling(): void {
    if (poll) return;
    poll = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") {
        void resync();
      }
    }, POLL_MS);
    if (!watching && typeof document !== "undefined") {
      watching = true;
      document.addEventListener("visibilitychange", onVisible);
      window.addEventListener("focus", onVisible);
    }
  }

  function stopPolling(): void {
    if (poll) clearInterval(poll);
    poll = undefined;
    if (watching && typeof document !== "undefined") {
      watching = false;
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("focus", onVisible);
    }
  }

  function onVisible(): void {
    if (document.visibilityState === "visible") void resync();
  }

  function scheduleResync(): void {
    if (pendingResync) return;
    pendingResync = setTimeout(() => {
      pendingResync = undefined;
      void resync();
    }, RESYNC_MS);
  }

  /** Apply one broker event to the rows it can prove, unconfirmed. */
  function applyEvent(account: string, event: Json): void {
    const type = text(event.type);
    const rows = state.positions[account] ?? [];
    if (type === "filled") {
      const id = text(event.position_id);
      if (!id || rows.some((row) => row.id === id)) return;
      const row: TradingPosition = {
        id,
        accountId: account,
        symbol: text(event.symbol),
        side: text(event.side),
        lots: number(event.lots),
        entry: number(event.price),
        stop: null,
        take: null,
        openedAt: number(event.ts),
        confirmed: false,
      };
      set({ positions: { ...state.positions, [account]: [...rows, row] } });
      return;
    }
    if (type === "closed") {
      const id = text(event.position_id);
      const lots = number(event.lots);
      const known = rows.find((row) => row.id === id);
      if (!known) return;
      const whole = lots >= known.lots - 1e-9;
      set({
        positions: {
          ...state.positions,
          [account]: whole
            ? rows.filter((row) => row.id !== id)
            : rows.map((row) =>
                row.id === id ? { ...row, lots: Math.max(0, row.lots - lots), confirmed: false } : row,
              ),
        },
      });
      return;
    }
    if (type === "cancelled") {
      const id = text(event.order_id);
      const working = state.orders[account] ?? [];
      if (!working.some((row) => row.id === id)) return;
      set({
        orders: {
          ...state.orders,
          [account]: working.filter((row) => row.id !== id),
        },
      });
    }
  }

  function connect(): void {
    if (stopped || state.selected.length === 0) return;
    const ws = new WebSocket(websocketUrl(baseUrl));
    socket = ws;
    ws.onopen = () => {
      set({ connected: true, error: null });
      // Whatever happened while the socket was down is only in the server.
      void resync();
    };
    ws.onmessage = (message: { data: string }) => {
      let payload: Json;
      try {
        payload = JSON.parse(message.data) as Json;
      } catch {
        return;
      }
      if (payload.t !== "trade") return;
      const account = text(payload.account);
      if (!state.selected.includes(account)) return;
      const event = (payload.event ?? {}) as Json;
      applyEvent(account, event);
      scheduleResync();
    };
    ws.onclose = () => {
      if (socket !== ws) return;
      socket = null;
      set({ connected: false });
      if (stopped) return;
      retry = setTimeout(connect, RECONNECT_MS);
    };
    ws.onerror = () => ws.close();
  }

  function disconnect(): void {
    const ws = socket;
    socket = null;
    if (ws) {
      ws.onclose = null;
      ws.close();
    }
    if (retry) clearTimeout(retry);
    retry = undefined;
  }

  function restart(): void {
    disconnect();
    if (state.selected.length === 0) {
      stopPolling();
      set({
        connected: false,
        lastSync: null,
        positions: {},
        orders: {},
        balances: {},
        managed: {},
        accountErrors: {},
      });
      return;
    }
    connect();
    startPolling();
    void resync();
  }

  return {
    getState: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    start: async () => {
      stopped = false;
      try {
        const accounts = await loadAccounts();
        set({ accounts, error: null });
        // Keep only selections that still exist; a deleted account's id from
        // the sync cache must not hide every remaining account.
        const available = new Set(accounts.map((account) => account.id));
        let selected = state.selected.filter((id) => available.has(id));
        // Nothing valid selected: the first trading account that may trade is
        // the sensible default, the panel can change it later.
        if (selected.length === 0) {
          const first = accounts.find((account) => account.tradingEnabled) ?? accounts[0];
          selected = first ? [first.id] : [];
        }
        if (
          selected.length !== state.selected.length ||
          selected.some((id, index) => id !== state.selected[index])
        ) {
          safeStorage.setJSON(SELECTION_KEY, selected);
          set({ selected });
        }
      } catch (error) {
        set({ error: error instanceof Error ? error.message : String(error) });
      }
      restart();
    },
    stop: () => {
      stopped = true;
      disconnect();
      stopPolling();
      if (pendingResync) clearTimeout(pendingResync);
      pendingResync = undefined;
      set({ connected: false });
    },
    refresh: async () => {
      try {
        set({ accounts: await loadAccounts(), error: null });
      } catch (error) {
        set({ error: error instanceof Error ? error.message : String(error) });
      }
      await resync();
    },
    select: (ids) => {
      const selected = [...new Set(ids)];
      safeStorage.setJSON(SELECTION_KEY, selected);
      set({ selected });
      restart();
    },
    selectGroup: (groupName) => {
      const ids = state.accounts
        .filter((account) => account.groupName === groupName)
        .map((account) => account.id);
      safeStorage.setJSON(SELECTION_KEY, ids);
      set({ selected: ids });
      restart();
    },
    resync,
  };
}

/** One store per tab: the bar, the chart layer and the panels read it. */
export const tradingStore = createTradingStore("");

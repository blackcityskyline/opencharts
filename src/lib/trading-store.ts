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

export interface TradingAccount {
  id: string;
  label: string;
  platform: string;
  mode: string;
  groupName: string;
  tags: string[];
  tradingEnabled: boolean;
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

function accountOf(row: Json): TradingAccount {
  return {
    id: text(row.id),
    label: text(row.label),
    platform: text(row.platform),
    mode: text(row.mode),
    groupName: text(row.groupName ?? row.group_name),
    tags: Array.isArray(row.tags) ? row.tags.filter((tag): tag is string => typeof tag === "string") : [],
    tradingEnabled: (row.tradingEnabled ?? row.trading_enabled) === true,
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
  };
  const listeners = new Set<() => void>();
  let socket: WebSocket | null = null;
  let stopped = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let pendingResync: ReturnType<typeof setTimeout> | undefined;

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

  async function loadAccounts(): Promise<TradingAccount[]> {
    const rows = await call<Json[]>("/accounts");
    return Array.isArray(rows) ? rows.map(accountOf) : [];
  }

  async function resync(): Promise<void> {
    const selected = state.selected;
    if (selected.length === 0) return;
    try {
      const [results, managerRows] = await Promise.all([
        Promise.all(
          selected.map(async (id) => {
          const header = { "x-ocd-account": id };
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
          }),
        ),
        // A terminal without the manager route still shows positions.
        call<{ trades: Json[] }>("/trading/manager").catch(() => ({ trades: [] as Json[] })),
      ]);
      // A selection change may have landed while the requests were in flight;
      // the newest selection wins, so drop accounts nobody is looking at.
      const still = new Set(state.selected);
      const positions = { ...state.positions };
      const orders = { ...state.orders };
      const balances = { ...state.balances };
      for (const { id, positions: rows, orders: working, balance } of results) {
        if (!still.has(id)) continue;
        positions[id] = rows;
        orders[id] = working;
        balances[id] = balance;
      }
      for (const id of Object.keys(positions)) if (!still.has(id)) delete positions[id];
      for (const id of Object.keys(orders)) if (!still.has(id)) delete orders[id];
      for (const id of Object.keys(balances)) if (!still.has(id)) delete balances[id];
      const managed: Record<string, ManagedTrade[]> = {};
      for (const row of managerRows.trades ?? []) {
        const trade = managedOf(row);
        if (!trade || !still.has(trade.accountId)) continue;
        (managed[trade.accountId] ??= []).push(trade);
      }
      set({ positions, orders, balances, managed, lastSync: Date.now(), error: null });
    } catch (error) {
      set({ error: error instanceof Error ? error.message : String(error) });
    }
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
      set({
        connected: false,
        lastSync: null,
        positions: {},
        orders: {},
        balances: {},
        managed: {},
      });
      return;
    }
    connect();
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

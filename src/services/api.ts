import { getAdapter } from "../adapter/registry.ts";
import type { OrderModification, PositionModification } from "../adapter/types.ts";
import { uid } from "../lib/uid.ts";
import { isIntervalServed, timeframeMeta, type DrawingLine } from "../pages/trading/constants.ts";
import { aggregateCandles, baseIntervalFor } from "../pages/trading/interval-resample.ts";
import type { AccountMetricsResponse } from "./api/auth.ts";
import type {
  CreateJournalEntryInput,
  JournalEntriesResponse,
  JournalEntry,
  UpdateJournalEntryInput,
} from "./api/journal.ts";
import type { MarketDataCandlesPayload } from "./api/market-data.ts";
import * as replay from "./replay.ts";
import { replayApi } from "../ocd/replay.ts";
import { ocdBaseUrl } from "../ocd/alerts.ts";
import type { Account, Candle, Order, PlaceOrderInput, Position, Symbol } from "./schemas.ts";

/**
 * Internal data facade.
 *
 * Everything in the terminal reads and writes through this object, and every
 * method here resolves against whatever adapter is installed (see
 * `src/adapter/`). Applications never implement this shape — they implement
 * the much smaller `OpenChartsAdapter` contract, and this layer maps it onto
 * the calls the UI has always made.
 *
 * Keeping the mapping in one place means the public contract can stay small and
 * stable while the internals are free to change.
 */

export const API_BASE = "";

export class ApiError extends Error {
  status: number;
  code: string;
  constructor(message: string, status = 0, code = "API_ERROR") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/** Trading is optional in the contract; tell the caller plainly when it is absent. */
function trading() {
  const gateway = getAdapter().trading;
  if (!gateway) {
    throw new ApiError(
      "This OpenCharts adapter provides market data only — trading is not available.",
      501,
      "TRADING_UNSUPPORTED",
    );
  }
  return gateway;
}

// ── Storage-backed user data ──────────────────────────────
// Drawings, chart templates and journal entries go through the adapter's
// storage driver so an integrator can keep them with the user's account.

async function readJSON<T>(key: string, fallback: T): Promise<T> {
  const storage = getAdapter().storage;
  if (!storage) return fallback;
  try {
    const raw = await storage.get(key);
    if (raw == null) return fallback;
    const parsed: unknown = JSON.parse(raw);
    return (parsed ?? fallback) as T;
  } catch {
    return fallback;
  }
}

async function writeJSON(key: string, value: unknown): Promise<void> {
  const storage = getAdapter().storage;
  if (!storage) return;
  try {
    await storage.set(key, JSON.stringify(value));
  } catch {
    // Callers that report success (journal entries) must not lie about a
    // failed write; drawings catch this and keep their local copy.
    throw new ApiError("Could not save data to storage", 500, "STORAGE_WRITE_FAILED");
  }
}

/** Journal read-modify-writes share one key; serialize them so concurrent saves do not drop entries. */
let journalChain: Promise<void> = Promise.resolve();
function journalSerial<T>(run: () => Promise<T>): Promise<T> {
  const result = journalChain.then(run, run);
  journalChain = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}

const DRAW_KEY = (symbol: string) => `oc_drawings_${symbol}`;
const JOURNAL_KEY = "oc_journal_entries";

const chartDrawings = {
  list: async (symbol: string): Promise<DrawingLine[]> => {
    const list = await readJSON<DrawingLine[]>(DRAW_KEY(symbol), []);
    return Array.isArray(list) ? list : [];
  },
  save: async (symbol: string, _timeframe: string, drawing: DrawingLine) => {
    const list = (await chartDrawings.list(symbol)).filter((d) => d.id !== drawing.id);
    list.push(drawing);
    await writeJSON(DRAW_KEY(symbol), list);
    return { saved: true };
  },
  /** Several drawings in one write; `save` per drawing raced on the list. */
  saveMany: async (symbol: string, _timeframe: string, drawings: DrawingLine[]) => {
    const ids = new Set(drawings.map((d) => d.id));
    const list = (await chartDrawings.list(symbol)).filter((d) => !ids.has(d.id));
    list.push(...drawings);
    await writeJSON(DRAW_KEY(symbol), list);
    return { saved: true };
  },
  remove: async (drawingId: string) => {
    // Drawing ids are unique across symbols, so the owning list is unknown
    // without checking each one.
    const symbols = await api.getSymbols();
    for (const symbol of symbols) {
      const list = await chartDrawings.list(symbol.name);
      if (list.some((d) => d.id === drawingId)) {
        await writeJSON(
          DRAW_KEY(symbol.name),
          list.filter((d) => d.id !== drawingId),
        );
      }
    }
    return { deleted: true };
  },
  /** One selection delete: one read-modify-write, like `saveMany`. The caller
   *  knows the owning symbol, so there is no scan of every symbol's list. */
  removeMany: async (symbol: string, drawingIds: string[]) => {
    const ids = new Set(drawingIds);
    const list = await chartDrawings.list(symbol);
    await writeJSON(
      DRAW_KEY(symbol),
      list.filter((d) => !ids.has(d.id)),
    );
    return { deleted: true };
  },
  clear: async (symbol: string) => {
    await writeJSON(DRAW_KEY(symbol), []);
    return { cleared: true };
  },
};

// ── Derived responses ─────────────────────────────────────

function metricsFrom(account: Account): AccountMetricsResponse {
  return {
    accountId: account.id,
    equity: account.equity,
    balance: account.balance,
    freeMargin: account.freeMargin,
    marginUsed: account.margin,
    floatingPnl: account.equity - account.balance,
    dailyPnl: 0,
    ddDaily: null,
    ddDailyMax: null,
    ddTotal: null,
    ddTotalMax: null,
    ddTrailing: null,
    ddTrailingMax: null,
    trailingDrawdownFloor: null,
    trailingDrawdownPeak: null,
    trailingDrawdownMode: null,
    trailingDrawdownTrailMode: null,
    trailingDrawdownFloorLocked: false,
    trailingDrawdownTrailToBreakeven: false,
    profitTargetPercent: null,
    profitTargetProgress: 0,
    minTradingDays: null,
    tradingDaysCompleted: 0,
    minDaysProgress: 0,
    status: account.status,
    phase: account.phase,
    highWaterMark: account.balance,
    startingBalance: account.template?.startingBalance ?? account.balance,
    currency: "USD",
    lastMarkTs: new Date().toISOString(),
  } as AccountMetricsResponse;
}

const candlesPayload = (candles: Candle[]): MarketDataCandlesPayload => ({
  candles: candles.map((c) => ({ ...c, timestamp: c.time * 1000 })),
  metadata: { isPartial: false, backfillQueued: false, historicalCoverageStart: null },
});

const DEMO_USER = {
  id: "demo-user",
  email: "demo@opencharts.dev",
  firstName: "Demo",
  lastName: "Trader",
  roles: ["trader"],
  status: "ACTIVE",
  createdAt: new Date().toISOString(),
};

type AuthResponse = { accessToken: string; refreshToken: string; user: typeof DEMO_USER };
const authResponse = (): AuthResponse => ({
  accessToken: "local",
  refreshToken: "local",
  user: DEMO_USER,
});

export const api = {
  // ── Session ──
  // OpenCharts ships no authentication: the host application owns identity and
  // decides what its adapter exposes. These keep the existing store happy.
  login: (_email: string, _password: string): Promise<AuthResponse> =>
    Promise.resolve(authResponse()),
  demoLogin: (): Promise<AuthResponse> => Promise.resolve(authResponse()),
  completeMfaLogin: (_token: string, _code: string): Promise<AuthResponse> =>
    Promise.resolve(authResponse()),
  logout: (_refreshToken?: string) => Promise.resolve({ success: true }),
  refreshToken: (_token: string) =>
    Promise.resolve({ accessToken: "local", refreshToken: "local" }),

  // ── Market data ──
  getSymbols: async (): Promise<Symbol[]> => getAdapter().marketData.getSymbols(),

  getCandles: async (
    symbol: string,
    timeframe: string,
    limit?: number,
    range?: { fromMs?: number; toMs?: number },
  ): Promise<Candle[]> => {
    const marketData = getAdapter().marketData;
    const served = marketData.supportedIntervals;
    if (isIntervalServed(timeframe, served)) {
      return marketData.getCandles({
        symbol,
        timeframe,
        limit,
        fromMs: range?.fromMs,
        toMs: range?.toMs,
      });
    }
    // The feed serves a finer bar but not this one: build it here.
    const base = baseIntervalFor(timeframe, served);
    if (!base) {
      return marketData.getCandles({
        symbol,
        timeframe,
        limit,
        fromMs: range?.fromMs,
        toMs: range?.toMs,
      });
    }
    const ratio = Math.max(
      1,
      Math.round(timeframeMeta(timeframe).seconds / timeframeMeta(base).seconds),
    );
    const bars = await marketData.getCandles({
      symbol,
      timeframe: base,
      limit: limit == null ? undefined : Math.min(5000, limit * ratio + ratio),
      fromMs: range?.fromMs,
      toMs: range?.toMs,
    });
    const aggregated = aggregateCandles(bars, timeframe);
    return limit == null ? aggregated : aggregated.slice(-limit);
  },

  getCandlesWithMeta: async (
    symbol: string,
    timeframe: string,
    limit?: number,
    range?: { fromMs?: number; toMs?: number },
  ): Promise<MarketDataCandlesPayload> =>
    api.getCandles(symbol, timeframe, limit, range).then(candlesPayload),

  getTick: async (symbol: string) => {
    const quote = await getAdapter().marketData.getQuote?.(symbol);
    // No quote is not a quote of zero: the terminal leaves the price blank
    // until a real tick, instead of painting 0.00000 for the switch (28.4).
    if (!quote) return null;
    const live = Number.isFinite(quote.bid) && Number.isFinite(quote.ask) && quote.bid > 0 && quote.ask > 0;
    return live ? quote : null;
  },

  getMarketDataHealth: () => Promise.resolve({ status: "ok" as const }),

  /** No calendar provider in the contract; hosts render their own if they have one. */
  getEconomicCalendar: (_currencies: string[], _from?: string, _to?: string) =>
    Promise.resolve([]),

  // ── Accounts ──
  // These are `async` so a missing gateway (or a throwing one) rejects rather
  // than throwing synchronously past the caller's .catch().
  getMyAccounts: async (): Promise<Account[]> => trading().getAccounts(),
  getAccountMetrics: async (accountId: string): Promise<AccountMetricsResponse> => {
    const accounts = await trading().getAccounts();
    const account = accounts.find((a) => a.id === accountId);
    if (!account) throw new ApiError("Account not found", 404, "ACCOUNT_NOT_FOUND");
    return metricsFrom(account);
  },

  // ── Trading ──
  getPositions: async (accountId: string): Promise<Position[]> =>
    trading().getPositions(accountId),
  getOrders: async (accountId: string, status?: string): Promise<Order[]> =>
    trading().getOrders(accountId, status),
  getClosedPositions: async (accountId: string, page = 1) =>
    trading().getClosedPositions(accountId, page),

  placeOrder: async (input: PlaceOrderInput): Promise<Order> => trading().placeOrder(input),
  modifyOrder: async (orderId: string, modification: OrderModification): Promise<Order> =>
    trading().modifyOrder(orderId, modification),
  cancelOrder: async (orderId: string) => {
    await trading().cancelOrder(orderId);
    return { success: true };
  },
  cancelAllOrders: async (accountId?: string) => {
    await trading().cancelAllOrders(accountId);
    return { success: true };
  },
  closePosition: async (positionId: string, quantity?: number) => {
    await trading().closePosition(positionId, quantity);
    return { success: true };
  },
  closeAllPositions: async (accountId?: string) => {
    await trading().closeAllPositions(accountId);
    return { success: true };
  },
  modifyPosition: async (
    positionId: string,
    modification: PositionModification,
  ): Promise<Position> => trading().modifyPosition(positionId, modification),

  // ── Chart persistence ──
  chartDrawings,
  getPreferences: (): Promise<Record<string, string> | null> => Promise.resolve(null),
  savePreferences: (_prefs: Record<string, string>) => Promise.resolve({ success: true }),

  // ── Trade journal ──
  getJournalEntries: async (
    accountId: string,
    opts?: { limit?: number; symbol?: string },
  ): Promise<JournalEntriesResponse> =>
    journalSerial(async () => {
      const all = await readJSON<JournalEntry[]>(JOURNAL_KEY, []);
      let entries = (Array.isArray(all) ? all : []).filter((e) => e.accountId === accountId);
      if (opts?.symbol) entries = entries.filter((e) => e.symbolName === opts.symbol);
      const total = entries.length;
      if (opts?.limit != null && opts.limit > 0) entries = entries.slice(0, opts.limit);
      return { entries, total };
    }),
  createJournalEntry: async (data: CreateJournalEntryInput): Promise<JournalEntry> =>
    journalSerial(async () => {
      const entry: JournalEntry = {
        id: uid(),
        accountId: data.accountId,
        positionId: data.positionId ?? null,
        symbolName: data.symbolName ?? null,
        side: data.side ?? null,
        entryPrice: data.entryPrice ?? null,
        exitPrice: data.exitPrice ?? null,
        pnl: data.pnl ?? null,
        emotion: data.emotion ?? null,
        setupType: null,
        rating: data.rating ?? null,
        tags: data.tags ?? [],
        notes: data.notes ?? "",
        createdAt: new Date().toISOString(),
      };
      const all = await readJSON<JournalEntry[]>(JOURNAL_KEY, []);
      await writeJSON(JOURNAL_KEY, [entry, ...(Array.isArray(all) ? all : [])]);
      return entry;
    }),
  updateJournalEntry: async (
    id: string,
    data: UpdateJournalEntryInput,
    accountId?: string,
  ): Promise<JournalEntry | null> =>
    journalSerial(async () => {
      const all = await readJSON<JournalEntry[]>(JOURNAL_KEY, []);
      const list = Array.isArray(all) ? [...all] : [];
      const idx = list.findIndex((e) => e.id === id);
      if (idx < 0) return null;
      if (accountId !== undefined && list[idx]?.accountId !== accountId) return null;
      const updated: JournalEntry = {
        ...list[idx]!,
        ...(data.emotion !== undefined ? { emotion: data.emotion } : {}),
        ...(data.rating !== undefined ? { rating: data.rating } : {}),
        ...(data.tags !== undefined ? { tags: data.tags } : {}),
        ...(data.notes !== undefined ? { notes: data.notes } : {}),
      };
      list[idx] = updated;
      await writeJSON(JOURNAL_KEY, list);
      return updated;
    }),
  deleteJournalEntry: async (id: string, accountId?: string) =>
    journalSerial(async () => {
      const all = await readJSON<JournalEntry[]>(JOURNAL_KEY, []);
      const list = Array.isArray(all) ? all : [];
      const target = list.find((e) => e.id === id);
      if (!target || (accountId !== undefined && target.accountId !== accountId)) {
        return { success: false };
      }
      await writeJSON(
        JOURNAL_KEY,
        list.filter((e) => e.id !== id),
      );
      return { success: true };
    }),

  // ── Session replay ──
  // Built on top of `marketData.getCandles`, so replay works against any
  // adapter rather than needing one of its own.
  replayGetSession: (accountId: string, sessionDate: string, symbol?: string) =>
    replay.getSession(sessionDate, symbol, accountId),
  replayStart: async (
    accountId: string,
    sessionDate: string,
    speed = 1,
    symbol?: string,
    cursorTimestamp?: number,
  ) => {
    let serverId: string | null = null;
    if (import.meta.env.VITE_OCD === "1" && accountId) {
      const created = await replayApi.create(
        {
          accountId,
          ...(symbol ? { symbol } : {}),
          sessionDate,
          ...(cursorTimestamp != null && Number.isFinite(cursorTimestamp)
            ? { cursorTimestamp }
            : {}),
        },
        ocdBaseUrl(),
      );
      serverId = created.id;
    }
    const started = await replay.start(
      sessionDate,
      speed,
      symbol,
      accountId,
      cursorTimestamp,
    );
    if (serverId) replay.setServerSessionId(serverId);
    return started;
  },
  replayPause: (_accountId: string, _sessionDate: string) => {
    replay.pause();
    return Promise.resolve({ success: true });
  },
  replayResume: (_accountId: string, _sessionDate: string) => {
    replay.resume();
    return Promise.resolve({ success: true });
  },
  replayStop: async (_accountId: string, _sessionDate: string) => {
    const serverId = replay.getServerSessionId();
    replay.stop();
    if (serverId && import.meta.env.VITE_OCD === "1") {
      await replayApi.end(serverId, ocdBaseUrl()).catch(() => null);
      if (typeof window !== "undefined") {
        window.dispatchEvent(new Event("oc-replay-sessions-changed"));
      }
    }
    return { success: true };
  },
  replaySetSpeed: (_accountId: string, _sessionDate: string, speed: number) =>
    Promise.resolve(replay.setSpeed(speed)),
  replaySeek: (_accountId: string, _sessionDate: string, timestamp: string) =>
    Promise.resolve(replay.seek(timestamp)),
  replayPatchSession: async (
    _accountId: string,
    patch: { sessionDate?: string; cursorTimestamp?: number },
  ) => {
    replay.patchSession(patch);
    const serverId = replay.getServerSessionId();
    if (serverId && import.meta.env.VITE_OCD === "1" && patch.cursorTimestamp != null) {
      await replayApi
        .patch(serverId, { cursorTimestamp: patch.cursorTimestamp }, ocdBaseUrl())
        .catch(() => null);
    }
    return { success: true };
  },
};

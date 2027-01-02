import { create } from "zustand";
import { api } from "./api.ts";
import { clampReplaySpeed } from "./replay.ts";
import { wsClient } from "./ws.ts";
import type { Account, Order, Position, Symbol, User } from "./schemas.ts";
import { safeStorage } from "../lib/safe-storage.ts";
import { defaultLabSymbol } from "../lib/default-symbol.ts";
import { userData } from "../lib/user-data.ts";
import { parseInterval, timeframeMeta, type Timeframe } from "../pages/trading/constants.ts";
import { tickSizeDecimals } from "../pages/trading/utils.ts";

type LoginMfaResponse = {
  mfaRequired: true;
  mfaToken: string;
  userId: string;
};

// ── Auth Store ──────────────────────────────────────────────
interface AuthState {
  accessToken: string | null;
  refreshToken: string | null;
  user: User | null;
  isDemo: boolean;
  mfaPending: { mfaToken: string; userId: string } | null;
  login: (email: string, password: string) => Promise<void>;
  googleLogin: (credential: string, firmSlug: string) => Promise<void>;
  demoLogin: () => Promise<void>;
  completeMfa: (code: string) => Promise<void>;
  cancelMfa: () => void;
  logout: () => void;
  restoreSession: () => Promise<void>;
}

export const useAuthStore = create<AuthState>((set, get) => ({
  accessToken: safeStorage.getItem("access_token"),
  refreshToken: safeStorage.getItem("refresh_token"),
  user: safeStorage.getJSON<User | null>("user", null),
  isDemo: safeStorage.getItem("is_demo") === "true",
  mfaPending: null,

  login: async (email, password) => {
    stopTokenRefresh();
    const data = await api.login(email, password);
    // Check if MFA is required
    if ("mfaRequired" in data && data.mfaRequired) {
      const mfaData = data as unknown as LoginMfaResponse;
      set({
        mfaPending: {
          mfaToken: mfaData.mfaToken,
          userId: mfaData.userId,
        },
      });
      return;
    }
    safeStorage.setItem("access_token", data.accessToken);
    safeStorage.setItem("refresh_token", data.refreshToken);
    safeStorage.setItem("user", JSON.stringify(data.user));
    safeStorage.removeItem("is_demo");
    set({
      accessToken: data.accessToken,
      refreshToken: data.refreshToken,
      user: data.user,
      isDemo: false,
      mfaPending: null,
    });
    wsClient.connect(data.accessToken);
    startTokenRefresh();
  },

  googleLogin: async (credential, firmSlug) => {
    stopTokenRefresh();
    const BASE = import.meta.env.VITE_API_URL || "";
    const res = await fetch(`${BASE}/api/auth/google`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ credential, firmSlug }),
    });
    const json = await res.json().catch(() => null);
    if (!res.ok) throw new Error(json?.error?.message || "Google login failed");
    const data = json?.data ?? json;
    const validUser =
      data?.user &&
      typeof data.user === "object" &&
      (typeof data.user.id === "string" || typeof data.user.id === "number");
    if (
      typeof data?.accessToken !== "string" ||
      data.accessToken.length === 0 ||
      typeof data?.refreshToken !== "string" ||
      data.refreshToken.length === 0 ||
      !validUser
    ) {
      throw new Error("Google login returned an invalid session");
    }
    safeStorage.setItem("access_token", data.accessToken);
    safeStorage.setItem("refresh_token", data.refreshToken);
    safeStorage.setItem("user", JSON.stringify(data.user));
    safeStorage.removeItem("is_demo");
    set({
      accessToken: data.accessToken,
      refreshToken: data.refreshToken,
      user: data.user,
      isDemo: false,
      mfaPending: null,
    });
    wsClient.connect(data.accessToken);
    startTokenRefresh();
  },

  demoLogin: async () => {
    stopTokenRefresh();
    // Clear any stale account selection from a previous session
    safeStorage.removeItem("active_account");
    // Force dark mode for demo
    safeStorage.setItem("theme", "dark");
    const data = await api.demoLogin();
    safeStorage.setItem("access_token", data.accessToken);
    safeStorage.setItem("refresh_token", data.refreshToken);
    safeStorage.setItem("user", JSON.stringify(data.user));
    safeStorage.setItem("is_demo", "true");
    set({
      accessToken: data.accessToken,
      refreshToken: data.refreshToken,
      user: data.user,
      isDemo: true,
      mfaPending: null,
    });
    wsClient.connect(data.accessToken);
    startTokenRefresh();
  },

  completeMfa: async (code) => {
    stopTokenRefresh();
    const pending = get().mfaPending;
    if (!pending) throw new Error("No MFA pending");
    const data = await api.completeMfaLogin(pending.mfaToken, code);
    safeStorage.setItem("access_token", data.accessToken);
    safeStorage.setItem("refresh_token", data.refreshToken);
    safeStorage.setItem("user", JSON.stringify(data.user));
    set({
      accessToken: data.accessToken,
      refreshToken: data.refreshToken,
      user: data.user,
      mfaPending: null,
    });
    wsClient.connect(data.accessToken);
    startTokenRefresh();
  },

  cancelMfa: () => {
    set({ mfaPending: null });
  },

  logout: () => {
    stopTokenRefresh();
    // AUTH-VULN-06/07: Send refresh token to server for proper revocation
    const rt = safeStorage.getItem("refresh_token");
    api.logout(rt || undefined).catch(() => {});
    safeStorage.removeItem("access_token");
    safeStorage.removeItem("refresh_token");
    safeStorage.removeItem("user");
    safeStorage.removeItem("is_demo");
    safeStorage.removeItem("active_account");
    safeStorage.removeItem("oc_replay_session");
    set({ accessToken: null, refreshToken: null, user: null, isDemo: false });
    wsClient.disconnect();
  },

  restoreSession: async () => {
    const token = safeStorage.getItem("access_token");
    if (!token) return;
    const rt = safeStorage.getItem("refresh_token");
    // If the token is expired or within 5 minutes of expiry, refresh immediately
    // rather than waiting for the scheduler (which floors at 60s and won't help
    // a token that's already dead after the phone was locked).
    if (rt && isTokenStale(token)) {
      const epoch = refreshEpoch;
      try {
        const result = await api.refreshToken(rt);
        if (epoch !== refreshEpoch) return;
        safeStorage.setItem("access_token", result.accessToken);
        safeStorage.setItem("refresh_token", result.refreshToken);
        set({ accessToken: result.accessToken, refreshToken: result.refreshToken });
        wsClient.connect(result.accessToken);
        startTokenRefresh();
      } catch {
        if (epoch === refreshEpoch) get().logout();
      }
      return;
    }
    wsClient.connect(token);
    if (rt) startTokenRefresh();
  },
}));

// Silent token refresh - refresh 60s before expiry
let refreshTimer: ReturnType<typeof setTimeout> | null = null;
/** Invalidates an in-flight refresh when the session ends or changes. */
let refreshEpoch = 0;

function isTokenStale(token: string, thresholdMs = 5 * 60 * 1000): boolean {
  try {
    const payload = JSON.parse(atob(token.split(".")[1]!));
    return payload.exp * 1000 - Date.now() < thresholdMs;
  } catch {
    return true;
  }
}

// BUG-63 FIX: Calculate time-to-expiry from the JWT so the first refresh
// fires before the token actually expires, not on a blind 13-min interval.
// Floor is 60s — never refresh more often than once a minute, even if the
// token expiry math returns something tiny (clock skew, short-TTL token).
// Refreshing tighter than that just trips the gateway rate-limiter and
// cascades into a forced logout.
function getTokenExpiresIn(token: string): number {
  try {
    const payload = JSON.parse(atob(token.split(".")[1]!));
    const exp = payload.exp;
    if (typeof exp !== "number") return 13 * 60 * 1000; // fallback
    const msRemaining = exp * 1000 - Date.now();
    // Refresh 60 seconds before expiry, with a hard floor of 60s.
    return Math.max(msRemaining - 60_000, 60_000);
  } catch {
    return 13 * 60 * 1000; // fallback: 13 minutes
  }
}

function startTokenRefresh() {
  stopTokenRefresh();
  const epoch = refreshEpoch;

  let retries = 0;
  const MAX_RETRIES = 3;

  const doRefresh = async () => {
    const rt = safeStorage.getItem("refresh_token");
    if (!rt) return;
    try {
      const result = await api.refreshToken(rt);
      if (epoch !== refreshEpoch) return;
      retries = 0; // reset on success
      safeStorage.setItem("access_token", result.accessToken);
      safeStorage.setItem("refresh_token", result.refreshToken);
      useAuthStore.setState({
        accessToken: result.accessToken,
        refreshToken: result.refreshToken,
      });
      wsClient.reauthenticate(result.accessToken);
      // Schedule next refresh based on new token's expiry
      const nextDelay = getTokenExpiresIn(result.accessToken);
      refreshTimer = setTimeout(doRefresh, nextDelay);
    } catch {
      if (epoch !== refreshEpoch) return;
      retries++;
      if (retries <= MAX_RETRIES) {
        // Retry after a short backoff instead of logging out immediately
        const backoff = retries * 5_000; // 5s, 10s, 15s
        refreshTimer = setTimeout(doRefresh, backoff);
      } else {
        // All retries exhausted — force logout
        useAuthStore.getState().logout();
      }
    }
  };

  // Schedule first refresh based on current token's actual expiry
  const currentToken = safeStorage.getItem("access_token");
  const firstDelay = currentToken ? getTokenExpiresIn(currentToken) : 13 * 60 * 1000;
  refreshTimer = setTimeout(doRefresh, firstDelay);
}

function stopTokenRefresh() {
  refreshEpoch += 1;
  if (refreshTimer) {
    clearTimeout(refreshTimer);
    refreshTimer = null;
  }
}

// ── Trading Store ───────────────────────────────────────────
interface CandleBar {
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
  timestamp: number;
}

export type TickEntry = {
  bid: number;
  ask: number;
  timestamp: number;
  /** Pre-formatted with symbol-correct decimal places — avoids toFixed() during renders */
  bidFmt: string;
  askFmt: string;
};

// RAF tick buffers — batch all WS ticks arriving in one frame into a single set()
const _pendingTicks = new Map<string, TickEntry>();
let _tickRafId: number | null = null;
const _pendingLiveTicks = new Map<string, TickEntry>();
let _liveTickRafId: number | null = null;

/** Per-symbol decimal precision cache — populated on first tick, avoids O(n) symbol lookup per tick */
const _symbolDecimals = new Map<string, number>();
function _pipDecimals(tickSize?: number | null): number {
  if (!tickSize || !Number.isFinite(tickSize) || tickSize <= 0) return 5;
  return Math.min(10, tickSizeDecimals(tickSize));
}

interface TradingState {
  activeAccountId: string | null;
  accounts: Account[];
  positions: Position[];
  orders: Order[];
  symbols: Symbol[];
  selectedSymbol: string;
  /** Delayed ticks — HFT lag applied; what the account "sees" */
  ticks: Record<string, TickEntry>;
  /** Live (undelayed) ticks — pushed as HftLiveTick by ws-handler for HFT clients.
   *  Empty for non-HFT users. Replaces the 500ms REST poll for gap detection. */
  liveTicks: Record<string, TickEntry>;
  /** Latest WS candle update keyed by "symbol:timeframe" */
  liveCandleUpdates: Record<string, CandleBar>;
  /** Monotonic counter bumped on each ReplayStateChanged event — included in
   *  the candle query key so React Query treats every replay session as a
   *  brand-new query, eliminating any stale-data / structural-sharing issues. */
  replayVersion: number;
  /** Whether the market-data adapter is currently in replay mode (started, paused, or playing). */
  isReplaying: boolean;
  /** True only when replay is active but paused. */
  replayPaused: boolean;
  /** Playback pace: real seconds spent on one replay bar. */
  replaySecondsPerBar: number;
  /**
   * Replay bar interval, independent of the chart interval: stepping and play
   * advance this bar, whatever the chart is on.
   */
  replayBarInterval: Timeframe;
  /** Replay bar length in ms; also the step size for "next bar". */
  replayBarIntervalMs: number;
  /** Cursor position in the replay timeline (epoch ms). */
  replayCursorTimestamp: number | null;
  /** First and last step of the loaded session, for the scrubber. */
  replayBufferStart: number | null;
  replayBufferEnd: number | null;
  /** Session date (YYYY-MM-DD) of the active replay, set when replay starts. */
  replaySessionDate: string | null;
  /** Keep the chart scrolled to the replay cursor while it runs. */
  replayFollowChart: boolean;
  /** Market simulator armed: the next chart click starts replay on that bar. */
  replayArming: boolean;

  setActiveAccount: (id: string) => void;
  loadAccounts: () => Promise<void>;
  updateAccountInStore: (updated: Partial<Account> & Pick<Account, "id">) => void;
  loadPositions: () => Promise<void>;
  loadOrders: () => Promise<void>;
  loadSymbols: () => Promise<void>;
  updateTick: (symbolName: string, bid: number, ask: number, timestamp: number) => void;
  updateLiveTick: (symbolName: string, bid: number, ask: number, timestamp: number) => void;
  updateCandleFromWs: (symbol: string, timeframe: string, bar: CandleBar) => void;
  setSelectedSymbol: (symbol: string) => void;
  setPositions: (positions: Position[]) => void;
  setOrders: (orders: Order[]) => void;
  setReplaySessionDate: (date: string | null) => void;
  setReplaySecondsPerBar: (seconds: number) => void;
  setReplayFollowChart: (follow: boolean) => void;
  setReplayBarInterval: (tf: Timeframe) => void;
  setReplayBuffer: (start: number | null, end: number | null) => void;
  setReplayArming: (arming: boolean) => void;
  /** 81.2: bars of chart history loaded to the left of the replay cursor. */
  replayHistoryBars: number | null;
  setReplayHistoryBars: (count: number | null) => void;
  /** Bump replay version and update replay state — call on ReplayStateChanged WS events */
  onReplayStateChanged: (
    action: string,
    opts?: { speed?: number; cursorTimestamp?: number },
  ) => void;
}

/** Replay interval survives reloads, like the chart interval per symbol. */
const REPLAY_INTERVAL_KEY = "oc_replay_interval";
const REPLAY_SPEED_KEY = "oc_replay_speed";

function storedReplaySpeed(): number {
  const raw = Number(userData.get(REPLAY_SPEED_KEY));
  if (!Number.isFinite(raw) || raw <= 0) return 1;
  return clampReplaySpeed(raw);
}

const STORED_REPLAY_INTERVAL: Timeframe = (() => {
  const raw = userData.get(REPLAY_INTERVAL_KEY);
  return raw != null && parseInterval(raw) != null ? raw : "1m";
})();

function replayBarIntervalMsFor(tf: string): number {
  const seconds = timeframeMeta(tf).seconds;
  // Ticks have no time length; a minute keeps the transport sane if selected.
  return seconds > 0 ? seconds * 1000 : 60_000;
}

export const useTradingStore = create<TradingState>((set, get) => ({
  activeAccountId: safeStorage.getItem("active_account"),
  accounts: [],
  positions: [],
  orders: [],
  symbols: [],
  selectedSymbol: "BTCUSD",
  ticks: {},
  liveTicks: {},
  liveCandleUpdates: {},
  replayVersion: 0,
  isReplaying: false,
  replayPaused: false,
  replaySecondsPerBar: storedReplaySpeed(),
  replayBarInterval: STORED_REPLAY_INTERVAL,
  replayBarIntervalMs: replayBarIntervalMsFor(STORED_REPLAY_INTERVAL),
  replayCursorTimestamp: null,
  replayBufferStart: null,
  replayBufferEnd: null,
  replaySessionDate: null,
  replayFollowChart: true,
  replayArming: false,
  replayHistoryBars: null,

  setActiveAccount: (id) => {
    safeStorage.setItem("active_account", id);
    set({ activeAccountId: id });
  },

  loadAccounts: async () => {
    const userId = useAuthStore.getState().user?.id ?? null;
    const accounts = await api.getMyAccounts();
    if ((useAuthStore.getState().user?.id ?? null) !== userId) return;
    set({ accounts });
    const currentId = get().activeAccountId;
    // Auto-select first account if none selected OR if current selection isn't in the list
    const currentValid = currentId && accounts.some((account) => account.id === currentId);
    if (!currentValid && accounts.length > 0) {
      const firstAccountId = accounts[0]?.id;
      if (firstAccountId) get().setActiveAccount(firstAccountId);
    }
    // Register all account IDs with the WS client so EquityUpdated events are received
    wsClient.subscribeAccounts(accounts.map((account) => account.id));
  },

  updateAccountInStore: (updated) => {
    set((state) => ({
      accounts: state.accounts.map((account) =>
        account.id === updated.id ? { ...account, ...updated } : account,
      ),
    }));
  },

  loadPositions: async () => {
    const id = get().activeAccountId;
    if (!id) return;
    const userId = useAuthStore.getState().user?.id ?? null;
    const positions = await api.getPositions(id);
    if (get().activeAccountId !== id) return;
    if ((useAuthStore.getState().user?.id ?? null) !== userId) return;
    set({ positions });
  },

  loadOrders: async () => {
    const id = get().activeAccountId;
    if (!id) return;
    const userId = useAuthStore.getState().user?.id ?? null;
    const orders = await api.getOrders(id);
    if (get().activeAccountId !== id) return;
    if ((useAuthStore.getState().user?.id ?? null) !== userId) return;
    set({ orders });
  },

  loadSymbols: async () => {
    const symbols = await api.getSymbols();
    set({ symbols });
    // The default (BTCUSD) and any restored symbol may not exist for this
    // adapter — an FX-only feed, for one. Land on a real instrument, preferring
    // the Lab's source default rather than an arbitrary listing.
    if (symbols.length > 0 && !symbols.some((x) => x.name === get().selectedSymbol)) {
      const pick =
        defaultLabSymbol(symbols) ??
        symbols.find((x) => x.name === "BTC")?.name ??
        symbols[0]?.name;
      if (pick) get().setSelectedSymbol(pick);
    }
  },

  updateTick: (symbolName, bid, ask, timestamp) => {
    // 1. Check pending buffer (same-frame dedup with timestamp awareness)
    const pending = _pendingTicks.get(symbolName);
    if (pending) {
      if (pending.timestamp > timestamp) return;
      if (pending.bid === bid && pending.ask === ask && pending.timestamp >= timestamp) return;
    } else {
      // 2. When buffer is empty, also check committed state (cross-RAF dedup — prevents redundant flush)
      const committed = get().ticks[symbolName];
      if (committed) {
        if (committed.timestamp > timestamp) return;
        if (
          committed.bid === bid &&
          committed.ask === ask &&
          committed.timestamp >= timestamp
        )
          return;
      }
    }
    // 3. Resolve symbol-correct decimal precision (cached after first hit)
    if (!_symbolDecimals.has(symbolName)) {
      const sym = get().symbols.find((s) => s.name === symbolName);
      if (sym) _symbolDecimals.set(symbolName, _pipDecimals(sym.tickSize));
    }
    const decimals = _symbolDecimals.get(symbolName) ?? 5;
    _pendingTicks.set(symbolName, {
      bid,
      ask,
      timestamp,
      bidFmt: bid.toFixed(decimals),
      askFmt: ask.toFixed(decimals),
    });
    if (_tickRafId === null) {
      _tickRafId = requestAnimationFrame(() => {
        const updates = Object.fromEntries(_pendingTicks);
        // Clear BEFORE set() so any tick that arrives synchronously inside a Zustand
        // subscriber during set() goes into a fresh buffer and gets its own RAF.
        _pendingTicks.clear();
        _tickRafId = null;
        set((s) => ({ ticks: { ...s.ticks, ...updates } }));
      });
    }
  },

  updateLiveTick: (symbolName, bid, ask, timestamp) => {
    const pending = _pendingLiveTicks.get(symbolName);
    if (pending) {
      if (pending.timestamp > timestamp) return;
      if (pending.bid === bid && pending.ask === ask && pending.timestamp >= timestamp) return;
    } else {
      const committed = get().liveTicks[symbolName];
      if (committed) {
        if (committed.timestamp > timestamp) return;
        if (
          committed.bid === bid &&
          committed.ask === ask &&
          committed.timestamp >= timestamp
        )
          return;
      }
    }
    if (!_symbolDecimals.has(symbolName)) {
      const sym = get().symbols.find((s) => s.name === symbolName);
      if (sym) _symbolDecimals.set(symbolName, _pipDecimals(sym.tickSize));
    }
    const decimals = _symbolDecimals.get(symbolName) ?? 5;
    _pendingLiveTicks.set(symbolName, {
      bid,
      ask,
      timestamp,
      bidFmt: bid.toFixed(decimals),
      askFmt: ask.toFixed(decimals),
    });
    if (_liveTickRafId === null) {
      _liveTickRafId = requestAnimationFrame(() => {
        const updates = Object.fromEntries(_pendingLiveTicks);
        _pendingLiveTicks.clear();
        _liveTickRafId = null;
        set((s) => ({ liveTicks: { ...s.liveTicks, ...updates } }));
      });
    }
  },

  updateCandleFromWs: (symbol, timeframe, bar) => {
    const key = `${symbol}:${timeframe}`;
    set((state) => ({
      liveCandleUpdates: { ...state.liveCandleUpdates, [key]: bar },
    }));
  },

  setSelectedSymbol: (symbol) =>
    set((state) =>
      state.selectedSymbol === symbol
        ? { selectedSymbol: symbol }
        : { selectedSymbol: symbol, liveCandleUpdates: {} },
    ),
  setPositions: (positions) => set({ positions }),
  setOrders: (orders) => set({ orders }),
  setReplaySessionDate: (date) => set({ replaySessionDate: date }),
  setReplaySecondsPerBar: (seconds) => {
    const next = clampReplaySpeed(seconds);
    userData.set(REPLAY_SPEED_KEY, String(next));
    set({ replaySecondsPerBar: next });
  },
  setReplayFollowChart: (follow) => set({ replayFollowChart: follow }),
  setReplayBuffer: (start, end) => set({ replayBufferStart: start, replayBufferEnd: end }),
  setReplayBarInterval: (tf) => {
    userData.set(REPLAY_INTERVAL_KEY, tf);
    set({ replayBarInterval: tf, replayBarIntervalMs: replayBarIntervalMsFor(tf) });
  },
  setReplayArming: (arming) => set({ replayArming: arming }),
  setReplayHistoryBars: (count) => set({ replayHistoryBars: count }),

  onReplayStateChanged: (action, opts) => {
    set((state) => nextReplayState(state, action, opts));
  },
}));

/**
 * Play/pause state after a replay action. Seek and speed changes must not
 * alter it — a seek while paused stays paused; only transport actions and
 * stop change the flag.
 */
function replayPausedAfter(action: string, prevPaused: boolean): boolean {
  if (action === "stopped" || action === "started" || action === "resumed") return false;
  if (action === "paused") return true;
  return prevPaused;
}

function nextReplayState(
  state: Pick<
    TradingState,
    | "replayVersion"
    | "replayPaused"
    | "replaySecondsPerBar"
    | "replayCursorTimestamp"
    | "replaySessionDate"
    | "replayArming"
    | "replayHistoryBars"
    | "replayBufferStart"
    | "replayBufferEnd"
  >,
  action: string,
  opts?: { speed?: number; cursorTimestamp?: number },
): Partial<TradingState> {
  const isStopped = action === "stopped";
  return {
    replayVersion: state.replayVersion + 1,
    isReplaying: !isStopped,
    replayPaused: replayPausedAfter(action, state.replayPaused),
    replaySecondsPerBar: clampReplaySpeed(opts?.speed ?? state.replaySecondsPerBar),
    replayCursorTimestamp: isStopped
      ? null
      : (opts?.cursorTimestamp ?? state.replayCursorTimestamp),
    replaySessionDate: isStopped ? null : state.replaySessionDate,
    replayBufferStart: isStopped ? null : state.replayBufferStart,
    replayBufferEnd: isStopped ? null : state.replayBufferEnd,
    // A start consumes the pick; a stop cannot leave the chart armed.
    replayArming: isStopped || action === "started" ? false : state.replayArming,
    replayHistoryBars: isStopped ? null : state.replayHistoryBars,
    liveCandleUpdates: {},
  };
}

// Re-register account IDs on every WS (re)connect so sensitive-channel
// subscriptions (positions/orders/account/ledger) never go out with an empty
// accountIds filter after a reconnect, network blip, or token rotation.
let wasWsConnected = wsClient.state === "connected";
wsClient.onStateChange((state) => {
  if (state === "connected" && !wasWsConnected) {
    const accountIds = useTradingStore.getState().accounts.map((a) => a.id);
    if (accountIds.length > 0) wsClient.subscribeAccounts(accountIds);
  }
  wasWsConnected = state === "connected";
});

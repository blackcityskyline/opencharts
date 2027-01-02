import { getAdapter } from "../adapter/registry.ts";
import { safeStorage } from "../lib/safe-storage.ts";
import { uid } from "../lib/uid.ts";
import { publish } from "./demo/bus.ts";

/**
 * Session replay.
 *
 * The replay UI drives its own clock (useReplayPlayback runs a rAF loop over
 * the tick buffer); this module supplies the buffer and owns the transport
 * state, broadcasting `ReplayStateChanged` so the store and HUD stay in sync.
 *
 * The buffer comes from the installed adapter's `getCandles`, so replay works
 * against any backend rather than needing one of its own. A "session" is the
 * 1-minute history for the charted symbol on the requested date.
 */

export type ReplaySessionPayload = {
  replaySession: {
    id: string;
    status: string;
    speed: number;
    cursorTimestamp: string | null;
    sessionDate: string;
  };
  tickBuffer: Array<{ t: number; o: number; h: number; l: number; c: number; v: number }>;
  tradeEvents: Array<{
    id: string;
    type: "entry" | "exit" | "violation";
    timestamp: string;
    symbolName: string | null;
    side: string | null;
    price: number | null;
    pnl: number | null;
    ruleCode?: string;
  }>;
  meta: { primarySymbol: string | null; sessionDate: string; tickCount: number };
};

/** UI multipliers: 0.1x .. 100x. */
export const REPLAY_SPEED_MIN = 0.1;
export const REPLAY_SPEED_MAX = 100;
/** The same range stored as real seconds per bar. */
const PACE_MIN = 1 / REPLAY_SPEED_MAX;
const PACE_MAX = 1 / REPLAY_SPEED_MIN;

export function clampReplaySpeed(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 1;
  return Math.min(PACE_MAX, Math.max(PACE_MIN, value));
}

type SessionState = {
  id: string;
  status: "IDLE" | "PLAYING" | "PAUSED" | "STOPPED";
  speed: number;
  cursorTimestamp: number | null;
  sessionDate: string;
  symbol: string;
  accountId?: string;
  /** 78.2: server replay session id when the account is a lab account. */
  serverId?: string;
};

const SESSION_KEY = "oc_replay_session";

function validSaved(value: unknown): SessionState | null {
  if (!value || typeof value !== "object") return null;
  const row = value as Partial<SessionState>;
  if (
    typeof row.id !== "string" ||
    (row.status !== "PLAYING" && row.status !== "PAUSED") ||
    typeof row.sessionDate !== "string" ||
    typeof row.symbol !== "string" ||
    !Number.isFinite(row.speed) ||
    (row.cursorTimestamp != null && !Number.isFinite(row.cursorTimestamp))
  ) {
    return null;
  }
  return {
    id: row.id,
    status: row.status,
    speed: clampReplaySpeed(row.speed as number),
    cursorTimestamp: row.cursorTimestamp ?? null,
    sessionDate: row.sessionDate,
    symbol: row.symbol,
    ...(row.accountId ? { accountId: row.accountId } : {}),
    ...(typeof row.serverId === "string" && row.serverId ? { serverId: row.serverId } : {}),
  };
}

function loadSavedSession(): SessionState | null {
  return validSaved(safeStorage.getJSON<unknown>(SESSION_KEY, null));
}

function saveSession(): void {
  if (session) safeStorage.setJSON(SESSION_KEY, session);
  else safeStorage.removeItem(SESSION_KEY);
}

let session: SessionState | null = null;

/** Symbol to play back when the caller does not name one. */
const DEFAULT_SYMBOL = "BTCUSD";

/** Enough 1m bars to cover a trading day with room to spare. */
const SESSION_BAR_LIMIT = 2000;

/**
 * Bars revealed before playback begins. Starting exactly at the first bar
 * leaves the chart auto-fitting a single candle across the whole pane, which
 * looks broken for the first few seconds.
 */
const WARMUP_BARS = 30;

function emit(action: string, opts: { speed?: number; cursorTimestamp?: number } = {}): void {
  publish("market-data", { eventType: "ReplayStateChanged", action, ...opts });
}

function dayBounds(sessionDate: string): { startMs: number; endMs: number } {
  const startMs = new Date(`${sessionDate}T00:00:00`).getTime();
  return { startMs, endMs: startMs + 24 * 60 * 60 * 1000 };
}

function sameSession(
  state: SessionState | null,
  sessionDate: string,
  symbol: string,
  accountId?: string,
): state is SessionState {
  return (
    state != null &&
    state.sessionDate === sessionDate &&
    state.symbol === symbol &&
    state.accountId === accountId
  );
}

export async function getSession(
  sessionDate: string,
  symbol: string = DEFAULT_SYMBOL,
  accountId?: string,
): Promise<ReplaySessionPayload> {
  const restored = session ?? loadSavedSession();
  if (restored && sameSession(restored, sessionDate, symbol, accountId)) session = restored;
  const adapter = getAdapter();
  const { startMs, endMs } = dayBounds(sessionDate);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) {
    throw new Error("Invalid session date");
  }

  const bars = await adapter.marketData.getCandles({
    symbol,
    timeframe: "1m",
    limit: SESSION_BAR_LIMIT,
    fromMs: startMs,
    toMs: endMs,
  });

  const tickBuffer = bars
    .filter((c) => {
      const ms = c.time * 1000;
      return ms >= startMs && ms < endMs;
    })
    .map((c) => ({
      t: c.time * 1000,
      o: c.open,
      h: c.high,
      l: c.low,
      c: c.close,
      v: c.volume ?? 0,
    }));

  // Trades closed inside the replayed window become markers on the chart.
  let tradeEvents: ReplaySessionPayload["tradeEvents"] = [];
  if (adapter.trading && accountId) {
    try {
      const closed = await adapter.trading.getClosedPositions(accountId);
      tradeEvents = closed.data
        .filter((p) => {
          if (!p.closedAt) return false;
          const closedMs = Date.parse(p.closedAt);
          return Number.isFinite(closedMs) && closedMs >= startMs && closedMs < endMs;
        })
        .map((p) => ({
          id: p.id,
          type: "exit" as const,
          timestamp: p.closedAt as string,
          symbolName: p.symbolName,
          side: p.side,
          price: p.exitPrice,
          pnl: p.realizedPnl,
        }));
    } catch {
      // Markers are a nicety — a gateway that cannot list closed trades still
      // gets a working replay.
    }
  }

  const active = sameSession(session, sessionDate, symbol, accountId) ? session : null;
  return {
    replaySession: {
      id: active?.id ?? uid(),
      status: active?.status ?? "IDLE",
      speed: active?.speed ?? 1,
      cursorTimestamp:
        active?.cursorTimestamp != null ? new Date(active.cursorTimestamp).toISOString() : null,
      sessionDate,
    },
    tickBuffer,
    tradeEvents,
    meta: {
      primarySymbol: tickBuffer.length > 0 ? symbol : null,
      sessionDate,
      tickCount: tickBuffer.length,
    },
  };
}

export async function start(
  sessionDate: string,
  speed = 1,
  symbol: string = DEFAULT_SYMBOL,
  accountId?: string,
  cursorTimestamp?: number,
): Promise<{ speed: number; seed: null }> {
  if (!Number.isFinite(speed) || speed < PACE_MIN || speed > PACE_MAX) {
    throw new Error("Invalid replay speed");
  }
  const payload = await getSession(sessionDate, symbol, accountId);
  const buffer = payload.tickBuffer;
  // A chosen cursor (a session open or random day) wins; otherwise leave at
  // least one bar after the cursor on a session with fewer bars than the warmup.
  const first =
    cursorTimestamp != null && Number.isFinite(cursorTimestamp)
      ? cursorTimestamp
      : buffer.length > 0
        ? (buffer[Math.max(0, Math.min(WARMUP_BARS, buffer.length - 2))]?.t ?? null)
        : null;

  session = {
    id: uid(),
    status: "PLAYING",
    speed,
    cursorTimestamp: first,
    sessionDate,
    symbol,
    accountId,
  };
  saveSession();
  emit("started", { speed, ...(first != null ? { cursorTimestamp: first } : {}) });
  return { speed, seed: null };
}

export function pause(): void {
  if (!session) return;
  session.status = "PAUSED";
  saveSession();
  emit("paused");
}

export function resume(): void {
  if (!session) return;
  session.status = "PLAYING";
  saveSession();
  emit("resumed");
}

export function stop(): void {
  if (session) session.status = "STOPPED";
  session = null;
  saveSession();
  emit("stopped");
}

export function setSpeed(speed: number): { speed: number } {
  if (!Number.isFinite(speed) || speed < PACE_MIN || speed > PACE_MAX) {
    throw new Error("Invalid replay speed");
  }
  if (session) {
    session.speed = speed;
    saveSession();
  }
  emit("speed", { speed });
  return { speed };
}

export function seek(timestamp: string | number): { cursorTimestamp: string } {
  const ms = typeof timestamp === "number" ? timestamp : Date.parse(timestamp);
  if (!Number.isFinite(ms)) throw new Error("Invalid replay timestamp");
  if (session) {
    session.cursorTimestamp = ms;
    saveSession();
  }
  emit("seek", { cursorTimestamp: ms });
  return { cursorTimestamp: new Date(ms).toISOString() };
}

/** Cursor persistence across reloads. */
export function patchSession(patch: { sessionDate?: string; cursorTimestamp?: number }): void {
  if (!session) return;
  if (patch.cursorTimestamp != null) session.cursorTimestamp = patch.cursorTimestamp;
  if (patch.sessionDate) session.sessionDate = patch.sessionDate;
  saveSession();
}

/** Attach the server replay session created for a lab account (78.2). */
export function setServerSessionId(serverId: string | null): void {
  const current = session ?? loadSavedSession();
  if (!current) return;
  if (serverId) current.serverId = serverId;
  else delete current.serverId;
  session = current;
  saveSession();
}

export function getServerSessionId(): string | null {
  return (session ?? loadSavedSession())?.serverId ?? null;
}

/** The live saved session, for restoring the store on app mount. */
export function activeSession(): Omit<SessionState, "id"> | null {
  const saved = session ?? loadSavedSession();
  return saved ? { ...saved } : null;
}

/** Persist the playback cursor locally without emitting a network event. */
export function rememberCursor(cursorMs: number): void {
  const current = session ?? loadSavedSession();
  if (!current || !Number.isFinite(cursorMs)) return;
  current.cursorTimestamp = cursorMs;
  session = current;
  saveSession();
}

/** Memory reset (a reload leaves the saved session in storage). */
export function __resetReplay(): void {
  session = null;
}

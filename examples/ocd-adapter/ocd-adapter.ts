import type {
  CandleRequest,
  ConnectionState,
  MarketDataSource,
  MarketEvent,
  OpenChartsAdapter,
  Unsubscribe,
} from "../../src/adapter/types.ts";
import type { Candle, Symbol } from "../../src/services/schemas.ts";
import { parseServerAlert, publishServerAlert } from "../../src/ocd/alerts.ts";
import {
  GRANULARITY,
  fromInstrument,
  toInstrument,
} from "../oanda-adapter/oanda-adapter.ts";

/**
 * Market data through `ocd` (docs/BACKEND.md → Market data).
 *
 * The browser talks to the server, never to OANDA: `/api/symbols` and
 * `/api/candles` proxy REST, `/ws` carries ticks and the upstream state. With
 * `VITE_OCD=1` the build needs no `VITE_OANDA_TOKEN` at all.
 *
 * ```ts
 * createOcdMarketData("");            // same origin, nginx proxies /api and /ws
 * createOcdMarketData("https://box:3443");
 * ```
 */

interface TickMessage {
  t: "tick";
  symbol: string;
  bid: number;
  ask: number;
  ts?: number;
}

interface StateMessage {
  t: "state";
  oanda?: "connected" | "reconnecting" | "down";
  /** One entry per `venue:market`, once more than one venue is on (25.9). */
  sources?: Record<string, "connected" | "reconnecting" | "down">;
}

type ServerMessage = TickMessage | StateMessage | { t: string };

const RECONNECT_BASE_MS = 1_000;
const RECONNECT_CAP_MS = 30_000;
/// A socket that stayed up this long was healthy: the next close starts over.
const HEALTHY_MS = 5_000;

function websocketUrl(origin: string): string {
  if (!origin) {
    const secure = window.location.protocol === "https:";
    return `${secure ? "wss" : "ws"}://${window.location.host}/ws`;
  }
  return `${origin.replace(/^http/, "ws")}/ws`;
}

/** Crypto ids (`bybit:BTCUSDT.P`) pass through; OANDA names are mapped. */
function isVenueId(symbol: string): boolean {
  return symbol.includes(":");
}

export function toServerSymbol(symbol: string): string {
  return isVenueId(symbol) ? symbol : toInstrument(symbol);
}

export function fromServerSymbol(symbol: string): string {
  return isVenueId(symbol) ? symbol : fromInstrument(symbol);
}

function serverState(message: StateMessage): ConnectionState {
  // `oanda` is the single-venue shape. With crypto on, the server also lists
  // each stream; one live venue is enough for the terminal to look connected.
  if (message.oanda === "connected") return "connected";
  const states = Object.values(message.sources ?? {});
  if (states.includes("connected")) return "connected";
  if (message.oanda === "reconnecting" || states.includes("reconnecting")) return "reconnecting";
  return "disconnected";
}

export function createOcdMarketData(baseUrl = ""): MarketDataSource {
  const origin = baseUrl.trim().replace(/\/+$/, "");

  const get = async <T>(path: string): Promise<T> => {
    const response = await fetch(`${origin}${path}`, { credentials: "include" });
    if (!response.ok) throw new Error(`ocd: GET ${path} → ${response.status}`);
    return (await response.json()) as T;
  };

  let symbols: Symbol[] | null = null;
  const handlers = new Set<(event: MarketEvent) => void>();
  const stateListeners = new Set<(state: ConnectionState) => void>();

  let socket: WebSocket | null = null;
  let stopped = false;
  let attempt = 0;
  let retry: ReturnType<typeof setTimeout> | null = null;
  let healthy: ReturnType<typeof setTimeout> | null = null;
  let state: ConnectionState = "disconnected";
  let interest: string[] = [];

  const setState = (next: ConnectionState) => {
    if (state === next) return;
    state = next;
    for (const listener of [...stateListeners]) {
      try {
        listener(next);
      } catch (error) {
        console.error("[ocd] state listener", error);
      }
    }
  };

  const emit = (event: MarketEvent) => {
    for (const handler of [...handlers]) {
      try {
        handler(event);
      } catch (error) {
        console.error("[ocd] subscriber", error);
      }
    }
  };

  const loadSymbols = async (): Promise<Symbol[]> => {
    if (!symbols) symbols = await get<Symbol[]>("/api/symbols");
    return symbols;
  };

  /**
   * Send the current set, and only that. The server subscribes to what a tab
   * asks for; falling back to the whole venue list meant ~3300 symbols per
   * socket and every venue streaming markets nobody looks at (26.3).
   */
  const sendInterest = (target: WebSocket) => {
    if (interest.length === 0) return;
    if (target.readyState === 1) {
      target.send(JSON.stringify({ t: "interest", symbols: interest }));
    }
  };

  const open = () => {
    if (socket || stopped) return;
    if (attempt === 0) setState("connecting");
    else setState("reconnecting");

    const next = new WebSocket(websocketUrl(origin));
    socket = next;

    next.onopen = () => {
      setState("connected");
      sendInterest(next);
      // Reset the backoff only once the socket has stayed up. Resetting on
      // `open` alone let a server that accepts and immediately drops keep the
      // client on the fastest retry forever.
      if (healthy != null) clearTimeout(healthy);
      healthy = setTimeout(() => {
        healthy = null;
        attempt = 0;
      }, HEALTHY_MS);
    };

    next.onmessage = (event) => {
      let message: ServerMessage;
      try {
        message = JSON.parse(String(event.data)) as ServerMessage;
      } catch {
        return;
      }
      if (message.t === "state") {
        setState(serverState(message as StateMessage));
        return;
      }
      if (message.t === "alert") {
        const alert = parseServerAlert(message);
        if (alert) publishServerAlert(alert);
        return;
      }
      if (message.t !== "tick") return;
      const tick = message as TickMessage;
      if (!Number.isFinite(tick.bid) || !Number.isFinite(tick.ask)) return;
      emit({
        type: "tick",
        symbol: fromServerSymbol(tick.symbol),
        bid: tick.bid,
        ask: tick.ask,
        timestamp: tick.ts == null ? Date.now() : tick.ts * 1000,
      });
    };

    next.onclose = () => {
      if (healthy != null) {
        clearTimeout(healthy);
        healthy = null;
      }
      if (socket === next) socket = null;
      if (stopped) return;
      setState("reconnecting");
      // The first retry is immediate: a phone-network blip or a 4000 resync
      // should not cost a full second of paused prices. Then 1 s, 2 s, 4 s …
      // capped, and a socket that stays up resets it.
      const delay =
        attempt === 0
          ? 0
          : Math.min(RECONNECT_CAP_MS, RECONNECT_BASE_MS * 2 ** (attempt - 1));
      attempt += 1;
      retry = setTimeout(open, delay);
    };
  };

  return {
    supportedIntervals: Object.keys(GRANULARITY),

    getSymbols: () => loadSymbols(),

    /**
     * The server's last tick for this symbol, so a switch paints a real quote
     * immediately instead of `0.00000` (28.4). `null` when nothing is known.
     */
    getQuote: async (symbol: string) => {
      const native = toServerSymbol(symbol);
      const response = await fetch(
        `${origin}/api/quotes?symbols=${encodeURIComponent(native)}`,
        { credentials: "include" },
      );
      if (!response.ok) throw new Error(`ocd: GET /api/quotes → ${response.status}`);
      const quotes = (await response.json()) as {
        symbol: string;
        bid: number;
        ask: number;
        ts: number;
      }[];
      const quote = quotes[0];
      if (!quote) return null;
      return { symbol, bid: quote.bid, ask: quote.ask, timestamp: quote.ts * 1000 };
    },

    getCandles: async (request: CandleRequest): Promise<Candle[]> => {
      // No local interval gate: each venue has its own list (Binance has 2h,
      // Bybit does not), so the server's answer decides (26.8).
      const params = new URLSearchParams({
        symbol: toServerSymbol(request.symbol),
        timeframe: request.timeframe,
      });
      if (request.limit != null) params.set("limit", String(request.limit));
      if (request.fromMs != null) params.set("fromMs", String(request.fromMs));
      if (request.toMs != null) params.set("toMs", String(request.toMs));

      const response = await fetch(`${origin}/api/candles?${params.toString()}`, {
        credentials: "include",
      });
      if (response.status === 400) {
        // "unknown timeframe 45m for binance; accepted: …" — an empty chart
        // hid which venue refused what (26.8).
        const body = (await response.json().catch(() => null)) as {
          error?: { message?: string; code?: string };
        } | null;
        const reason = body?.error?.message ?? body?.error?.code ?? "bad request";
        throw new Error(`ocd: ${reason}`);
      }
      if (!response.ok) throw new Error(`ocd: GET /api/candles → ${response.status}`);
      const candles = (await response.json()) as Candle[];
      // The server trims too; the contract is worth enforcing on this side.
      return candles.filter(
        (candle) =>
          (request.fromMs == null || candle.time * 1000 >= request.fromMs) &&
          (request.toMs == null || candle.time * 1000 < request.toMs),
      );
    },

    subscribe: (handler): Unsubscribe => {
      handlers.add(handler);
      return () => {
        handlers.delete(handler);
      };
    },

    // ponytail: one socket per tab would need the sync socket to share this
    // one; two is two connections, not two bugs.
    connect: () => {
      stopped = false;
      attempt = 0;
      open();
    },

    disconnect: () => {
      stopped = true;
      if (retry != null) clearTimeout(retry);
      retry = null;
      if (healthy != null) clearTimeout(healthy);
      healthy = null;
      socket?.close();
      socket = null;
      setState("disconnected");
    },

    getConnectionState: () => state,

    onConnectionChange: (listener) => {
      stateListeners.add(listener);
      listener(state);
      return () => {
        stateListeners.delete(listener);
      };
    },

    setSymbolInterest: (names: string[]) => {
      interest = [...new Set(names.map(toServerSymbol))];
      if (socket?.readyState === 1) {
        socket.send(JSON.stringify({ t: "interest", symbols: interest }));
      }
    },
  };
}

/** Server price feed + the bundled paper-trading engine and ocd storage. */
export async function createOcdPaperAdapter(baseUrl = ""): Promise<OpenChartsAdapter> {
  const [{ createDemoAdapter }, engine, { createOcdStorage }] = await Promise.all([
    import("../../src/adapter/demo.ts"),
    import("../../src/services/demo/engine.ts"),
    import("./ocd-storage.ts"),
  ]);

  const marketData = createOcdMarketData(baseUrl);
  const paper = createDemoAdapter();

  marketData.subscribe((event) => {
    if (event.type !== "tick") return;
    engine.mark(event.symbol, (event.bid + event.ask) / 2);
  });

  return {
    name: "ocd-paper",
    marketData,
    trading: paper.trading,
    storage: createOcdStorage(baseUrl),
  };
}

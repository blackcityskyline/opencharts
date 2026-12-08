import type {
  CandleRequest,
  ConnectionState,
  MarketDataSource,
  MarketEvent,
  OpenChartsAdapter,
  Quote,
  Unsubscribe,
} from "../../src/adapter/types.ts";
import type { Candle, Symbol } from "../../src/services/schemas.ts";

/**
 * Live FX adapter for OANDA's v20 REST + streaming API (practice host).
 *
 * Browser-safe: OANDA answers CORS for the REST and streaming hosts, so no
 * proxy is needed. Credentials come from build-time env:
 *   VITE_OANDA_TOKEN, VITE_OANDA_ACCOUNT_ID, optional VITE_OANDA_SYMBOLS.
 *
 * Trading is the bundled paper engine, as in the Binance example: quotes are
 * real, fills are simulated.
 */

const REST = "https://api-fxpractice.oanda.com";
const STREAM = "https://stream-fxpractice.oanda.com";

const TOKEN_ENV = "VITE_OANDA_TOKEN";
const ACCOUNT_ENV = "VITE_OANDA_ACCOUNT_ID";

/**
 * Optional explicit symbol list (`VITE_OANDA_SYMBOLS=AAPL,US30USD`). When it is
 * absent the adapter offers every instrument the account can trade and streams
 * all of them, so the terminal shows the whole OANDA universe and not just the
 * majors.
 */
const ENV_SYMBOLS: string[] | undefined = (import.meta.env.VITE_OANDA_SYMBOLS as
  | string
  | undefined)
  ?.split(",")
  .map((s) => s.trim().toUpperCase())
  .filter(Boolean);

/** Symbols that do not follow the 6-letter FX pair rule. */
const NON_FX: Record<string, string> = {
  XAUUSD: "XAU_USD",
  XAGUSD: "XAG_USD",
  US30USD: "US30_USD",
  NAS100USD: "NAS100_USD",
  SPX500USD: "SPX500_USD",
};

/** OpenCharts timeframe → OANDA granularity. */
export const GRANULARITY: Record<string, string> = {
  "5s": "S5",
  "10s": "S10",
  "15s": "S15",
  "30s": "S30",
  "1m": "M1",
  "5m": "M5",
  "15m": "M15",
  "30m": "M30",
  "1h": "H1",
  "2h": "H2",
  "3h": "H3",
  "4h": "H4",
  "8h": "H8",
  "1d": "D",
  "1w": "W",
  "1M": "M",
};

// ── pure helpers (exported for tests) ─────────────────────

export function toInstrument(symbol: string): string {
  const s = symbol.toUpperCase();
  if (s.includes("_")) return s;
  if (NON_FX[s]) return NON_FX[s]!;
  return s.length === 6 ? `${s.slice(0, 3)}_${s.slice(3)}` : s;
}

export function fromInstrument(instrument: string): string {
  return instrument.replace("_", "").toUpperCase();
}

/** OANDA sends RFC3339 with nanoseconds; JS Date accepts at most 3 digits. */
export function toEpochSeconds(rfc3339: string): number {
  return Math.floor(Date.parse(rfc3339.replace(/(\.\d{3})\d*/, "$1")) / 1000);
}

interface OandaCandle {
  time: string;
  volume: number;
  complete: boolean;
  mid: { o: string; h: string; l: string; c: string };
}

export function oandaCandleToCandle(c: OandaCandle): Candle {
  return {
    time: toEpochSeconds(c.time),
    open: Number(c.mid.o),
    high: Number(c.mid.h),
    low: Number(c.mid.l),
    close: Number(c.mid.c),
    volume: Number(c.volume),
  };
}

interface OandaInstrument {
  name: string;
  type: string;
  displayName: string;
  displayPrecision: number;
  marginRate: number | string;
}

const CFD_CATEGORY: Array<[RegExp, string]> = [
  [/^(XPD|XPT)/, "METALS"],
  [/^(USB|DE10YB|UK10YB)/, "BONDS"],
  [/^(BCO|WTICO|NATGAS|WHEAT|CORN|SOYBN|SUGAR|XCU)/, "COMMODITIES"],
];

/** Market group shown in the symbol search and the watchlist. */
export function instrumentCategory(i: Pick<OandaInstrument, "name" | "type">): string {
  if (i.type === "CURRENCY") return "FOREX";
  if (i.type === "METAL") return "METALS";
  const name = i.name.toUpperCase();
  for (const [pattern, category] of CFD_CATEGORY) {
    if (pattern.test(name)) return category;
  }
  return "INDICES";
}

/** FOREX first, then the other groups alphabetically. */
const CATEGORY_ORDER = ["FOREX", "INDICES", "METALS", "COMMODITIES", "BONDS"];

export function oandaInstrumentToSymbol(i: OandaInstrument): Symbol {
  const tick = 10 ** i.displayPrecision;
  const marginRate = Number(i.marginRate) || 0.05;
  return {
    id: fromInstrument(i.name),
    name: fromInstrument(i.name),
    displayName: i.displayName,
    category: instrumentCategory(i),
    contractSize: 1,
    tickSize: tick,
    tickValue: tick,
    marginPercent: marginRate * 100,
    maxLeverage: Math.round(1 / marginRate),
    commission: 0,
    swapLong: 0,
    swapShort: 0,
    tradingHoursStart: null,
    tradingHoursEnd: null,
    isActive: true,
  };
}

// ── market data ───────────────────────────────────────────

function creds(): { token: string; account: string } {
  // Read at call time, not at import: the module is imported by tests that stub
  // the environment, and an import-time snapshot would pin `undefined`.
  const token = import.meta.env.VITE_OANDA_TOKEN as string | undefined;
  const account = import.meta.env.VITE_OANDA_ACCOUNT_ID as string | undefined;
  if (!token || !account) {
    throw new Error(
      `OANDA: set ${TOKEN_ENV} and ${ACCOUNT_ENV} in .env.local (practice host).`,
    );
  }
  return { token, account };
}

async function rest<T>(path: string): Promise<T> {
  const { token } = creds();
  const res = await fetch(`${REST}${path}`, { headers: { Authorization: `Bearer ${token}` } });
  if (!res.ok) throw new Error(`OANDA ${res.status}: ${await res.text()}`);
  return (await res.json()) as T;
}

export function createOandaMarketData(symbols?: string[]): MarketDataSource {
  // An explicit list (argument or env) pins the feed; otherwise every tradable
  // instrument of the account is offered and streamed.
  const pinned = (symbols ?? ENV_SYMBOLS)?.map(fromInstrument);
  let instruments: OandaInstrument[] | null = null;

  const loadInstruments = async (): Promise<OandaInstrument[]> => {
    if (instruments) return instruments;
    const data = await rest<{ instruments: OandaInstrument[] }>(
      `/v3/accounts/${creds().account}/instruments`,
    );
    instruments = data.instruments;
    return instruments;
  };

  const streamNames = async (): Promise<string[]> =>
    pinned ?? (await loadInstruments()).map((i) => i.name);
  const handlers = new Set<(e: MarketEvent) => void>();
  const stateListeners = new Set<(s: ConnectionState) => void>();

  let abort: AbortController | null = null;
  let closedByUs = false;
  let attempt = 0;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let state: ConnectionState = "disconnected";

  const setState = (next: ConnectionState) => {
    if (state === next) return;
    state = next;
    for (const l of [...stateListeners]) {
      try {
        l(next);
      } catch (err) {
        console.error("[oanda] state listener", err);
      }
    }
  };

  const emit = (e: MarketEvent) => {
    for (const h of [...handlers]) {
      try {
        h(e);
      } catch (err) {
        console.error("[oanda] subscriber", err);
      }
    }
  };

  const handleLine = (line: string) => {
    if (!line.trim()) return;
    let msg: {
      type?: string;
      instrument?: string;
      time?: string;
      bids?: { price: string }[];
      asks?: { price: string }[];
    };
    try {
      msg = JSON.parse(line);
    } catch {
      return;
    }
    if (msg.type !== "PRICE" || !msg.instrument || !msg.bids?.[0] || !msg.asks?.[0]) return;
    emit({
      type: "tick",
      symbol: fromInstrument(msg.instrument),
      bid: Number(msg.bids[0].price),
      ask: Number(msg.asks[0].price),
      timestamp: msg.time ? toEpochSeconds(msg.time) * 1000 : Date.now(),
    });
  };

  const open = async () => {
    if (abort) return;
    closedByUs = false;
    const { token, account } = creds();
    setState(attempt === 0 ? "connecting" : "reconnecting");

    const ctrl = new AbortController();
    abort = ctrl;
    try {
      const names = await streamNames();
      const qs = new URLSearchParams({ instruments: names.map(toInstrument).join(",") });
      const res = await fetch(`${STREAM}/v3/accounts/${account}/pricing/stream?${qs}`, {
        headers: { Authorization: `Bearer ${token}` },
        signal: ctrl.signal,
      });
      if (!res.ok || !res.body) throw new Error(`OANDA stream ${res.status}`);
      attempt = 0;
      setState("connected");

      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += value;
        const lines = buf.split("\n");
        buf = lines.pop() ?? "";
        for (const line of lines) handleLine(line);
      }
    } catch (err) {
      if (!closedByUs) console.error("[oanda] stream error", err);
    } finally {
      if (abort === ctrl) abort = null;
      if (closedByUs) {
        setState("disconnected");
      } else {
        setState("reconnecting");
        const delay = Math.min(30_000, 1_000 * 2 ** attempt);
        attempt += 1;
        reconnectTimer = setTimeout(() => void open(), delay);
      }
    }
  };

  return {
    supportedIntervals: Object.keys(GRANULARITY),
    getSymbols: async () => {
      const all = await loadInstruments();
      if (pinned) {
        const byName = new Map(all.map((i) => [fromInstrument(i.name), i]));
        return pinned
          .map((n) => byName.get(n))
          .filter((i): i is OandaInstrument => i != null)
          .map(oandaInstrumentToSymbol);
      }
      return all
        .map(oandaInstrumentToSymbol)
        .sort((a, b) => {
          const rank = (c: string) => {
            const i = CATEGORY_ORDER.indexOf(c);
            return i === -1 ? CATEGORY_ORDER.length : i;
          };
          return rank(a.category ?? "") - rank(b.category ?? "") || a.name.localeCompare(b.name);
        });
    },

    getCandles: async (request: CandleRequest): Promise<Candle[]> => {
      const granularity = GRANULARITY[request.timeframe];
      if (!granularity) return [];
      const inst = toInstrument(request.symbol);
      const count = String(Math.min(5000, Math.max(1, Math.floor(request.limit ?? 500))));

      const params = new URLSearchParams({ granularity, price: "M" });
      // OANDA rejects `from` + `to` when the window holds more than 5000 bars
      // ("Maximum value for 'count' exceeded"). The chart pages backwards, so
      // anchor on `to` and trim to the requested window below.
      if (request.toMs != null) {
        // An open session ends now, not at its nominal close: OANDA answers a
        // future `to` with 400 "Time is in the future" and replay never starts.
        params.set("to", new Date(Math.min(request.toMs, Date.now())).toISOString());
      } else if (request.fromMs != null) {
        params.set("from", new Date(request.fromMs).toISOString());
      }
      params.set("count", count);

      const data = await rest<{ candles: OandaCandle[] }>(
        `/v3/instruments/${inst}/candles?${params.toString()}`,
      );
      // Contract: oldest first, seconds, `toMs` exclusive.
      return data.candles
        .map(oandaCandleToCandle)
        .filter((c) => Number.isFinite(c.close))
        .filter(
          (c) =>
            (request.fromMs == null || c.time * 1000 >= request.fromMs) &&
            (request.toMs == null || c.time * 1000 < request.toMs),
        );
    },

    getQuote: async (symbol: string): Promise<Quote | null> => {
      const inst = toInstrument(symbol);
      const data = await rest<{
        prices: { bids: { price: string }[]; asks: { price: string }[] }[];
      }>(`/v3/accounts/${creds().account}/pricing?instruments=${inst}`);
      const p = data.prices?.[0];
      if (!p?.bids?.[0] || !p?.asks?.[0]) return null;
      return {
        symbol: fromInstrument(inst),
        bid: Number(p.bids[0].price),
        ask: Number(p.asks[0].price),
        timestamp: Date.now(),
      };
    },

    subscribe: (handler: (event: MarketEvent) => void): Unsubscribe => {
      handlers.add(handler);
      return () => {
        handlers.delete(handler);
      };
    },

    connect: () => void open(),

    disconnect: () => {
      closedByUs = true;
      if (reconnectTimer) clearTimeout(reconnectTimer);
      reconnectTimer = null;
      abort?.abort();
      abort = null;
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
  };
}

/** Live OANDA FX quotes + the bundled paper-trading engine. No real orders. */
export async function createOandaPaperAdapter(): Promise<OpenChartsAdapter> {
  const [{ createDemoAdapter }, engine] = await Promise.all([
    import("../../src/adapter/demo.ts"),
    import("../../src/services/demo/engine.ts"),
  ]);

  const marketData = createOandaMarketData();
  const paper = createDemoAdapter();

  marketData.subscribe((event) => {
    if (event.type !== "tick") return;
    engine.mark(event.symbol, (event.bid + event.ask) / 2);
  });

  return {
    name: "oanda-paper",
    marketData,
    trading: paper.trading,
    storage: paper.storage,
  };
}

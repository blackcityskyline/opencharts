import { afterEach, describe, expect, it, vi } from "vitest";

import { runAdapterConformance } from "@/adapter/conformance";
import type { Candle, Symbol } from "@/services/schemas";
import { onServerAlert, type ServerAlert } from "@/ocd/alerts";
import { createOcdMarketData } from "../../examples/ocd-adapter/ocd-adapter.ts";

/**
 * `createOcdMarketData` against a fake ocd: REST proxy, `/ws` ticks, the
 * upstream `state` messages and `interest`. The conformance suite runs on top
 * of the same stub, so this half of 19.4 is held to the adapter contract.
 */

const SYMBOL: Symbol = {
  id: "EURUSD",
  name: "EURUSD",
  displayName: "EUR/USD",
  category: "FOREX",
  contractSize: 1,
  tickSize: 0.00001,
  tickValue: 0.00001,
  marginPercent: 2,
  maxLeverage: 50,
  commission: 0,
  swapLong: 0,
  swapShort: 0,
  tradingHoursStart: null,
  tradingHoursEnd: null,
  isActive: true,
};

const XAU: Symbol = { ...SYMBOL, id: "XAUUSD", name: "XAUUSD", displayName: "Gold/USD" };

const START = 1_700_000_000;
const CANDLES: Candle[] = Array.from({ length: 200 }, (_, index) => ({
  time: START + index * 60,
  open: 1,
  high: 1.1,
  low: 0.9,
  close: 1 + index / 1_000,
  volume: 1,
}));

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

function stubFetch(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = new URL(typeof input === "string" ? input : input.toString(), "http://ocd.test");
      if (url.pathname === "/api/symbols") return json([SYMBOL, XAU]);
      if (url.pathname === "/api/quotes") {
        // The server omits ids it has no tick for.
        const wanted = (url.searchParams.get("symbols") ?? "").split(",");
        const known = wanted.filter((symbol) => symbol === "EUR_USD");
        return json(
          known.map((symbol) => ({ symbol, bid: 1.1, ask: 1.2, ts: START })),
        );
      }
      if (url.pathname !== "/api/candles") return new Response(null, { status: 404 });

      const fromMs = url.searchParams.get("fromMs");
      const toMs = url.searchParams.get("toMs");
      const limit = Number(url.searchParams.get("limit") ?? 500);
      const within = CANDLES.filter(
        (candle) =>
          (fromMs == null || candle.time * 1000 >= Number(fromMs)) &&
          (toMs == null || candle.time * 1000 < Number(toMs)),
      );
      return json(within.slice(-limit));
    }),
  );
}

type Handler = ((event: unknown) => void) | null;

class FakeSocket {
  static all: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: Handler = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: Handler = null;

  constructor(readonly url: string) {
    FakeSocket.all.push(this);
    queueMicrotask(() => {
      this.readyState = 1;
      this.onopen?.({});
    });
  }

  send(data: string): void {
    this.sent.push(data);
    const message = JSON.parse(data) as { t?: string; symbols?: string[] };
    if (message.t !== "interest" || !message.symbols?.length) return;
    // Answer the way the server does: a tick for a watched instrument.
    setTimeout(
      () =>
        this.emit({
          t: "tick",
          symbol: message.symbols![0],
          bid: 1.1,
          ask: 1.1002,
          ts: START,
        }),
      0,
    );
  }

  emit(message: unknown): void {
    this.onmessage?.({ data: JSON.stringify(message) });
  }

  close(): void {
    this.readyState = 3;
    queueMicrotask(() => this.onclose?.({}));
  }
}

function setup() {
  FakeSocket.all = [];
  stubFetch();
  vi.stubGlobal("WebSocket", FakeSocket);
  return { marketData: createOcdMarketData("http://ocd.test"), sockets: FakeSocket.all };
}

describe("ocd market data", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("proxies symbols and candles with the browser's window", async () => {
    const { marketData } = setup();
    expect((await marketData.getSymbols()).map((s) => s.name)).toEqual(["EURUSD", "XAUUSD"]);

    const candles = await marketData.getCandles({
      symbol: "EURUSD",
      timeframe: "1m",
      limit: 10,
      toMs: (START + 100 * 60) * 1000,
    });
    expect(candles).toHaveLength(10);
    expect(candles.at(-1)!.time).toBeLessThan(START + 100 * 60);
  });

  it("sends no interest until the terminal names what it shows", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    // Wait for `onopen`, which must not fall back to the whole symbol list.
    await vi.waitFor(() => expect(sockets[0]!.readyState).toBe(1));
    expect(sockets[0]!.sent).toEqual([]);
  });

  it("sends the terminal's symbols, converting only OANDA names", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(sockets[0]!.readyState).toBe(1));

    marketData.setSymbolInterest?.(["XAUUSD", "EURUSD", "XAUUSD"]);
    const messages = sockets[0]!.sent.map(
      (text) => JSON.parse(text) as { t: string; symbols: string[] },
    );
    expect(messages).toHaveLength(1);
    expect(messages[0]!.t).toBe("interest");
    expect(messages[0]!.symbols).toEqual(["XAU_USD", "EUR_USD"]);
  });

  it("streams ticks in the terminal's symbol form", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    const events: unknown[] = [];
    marketData.subscribe((event) => events.push(event));
    marketData.setSymbolInterest?.(["EURUSD"]);
    await vi.waitFor(() => expect(events.length).toBeGreaterThan(0));

    expect(events[0]).toEqual({
      type: "tick",
      symbol: "EURUSD",
      bid: 1.1,
      ask: 1.1002,
      timestamp: START * 1000,
    });
    expect(sockets[0]!.url).toBe("ws://ocd.test/ws");
  });

  it("hands server alerts to the terminal's alert listeners", async () => {
    const { marketData, sockets } = setup();
    const seen: ServerAlert[] = [];
    const stop = onServerAlert((alert) => seen.push(alert));
    marketData.connect?.();
    await vi.waitFor(() => expect(sockets[0]!.readyState).toBe(1));

    sockets[0]!.emit({
      t: "alert",
      id: 7,
      symbol: "EURUSD",
      kind: "horizontal",
      price: 1.2,
      ts: START,
      message: "EURUSD crossed horizontal at 1.2",
    });
    expect(seen).toEqual([
      {
        id: 7,
        symbol: "EURUSD",
        kind: "horizontal",
        price: 1.2,
        ts: START,
        message: "EURUSD crossed horizontal at 1.2",
      },
    ]);
    stop();
  });

  it("reports the upstream state and reconnects after the socket drops", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(marketData.getConnectionState?.()).toBe("connected"));

    sockets[0]!.emit({ t: "state", oanda: "reconnecting" });
    expect(marketData.getConnectionState?.()).toBe("reconnecting");
    sockets[0]!.emit({ t: "state", oanda: "down" });
    expect(marketData.getConnectionState?.()).toBe("disconnected");

    sockets[0]!.close();
    // The first retry is immediate, so the tab may never be observed in
    // "reconnecting": the second socket is the proof it reconnected (28.2).
    await vi.waitFor(() => expect(sockets).toHaveLength(2), { timeout: 3_000 });
    await vi.waitFor(() => expect(marketData.getConnectionState?.()).toBe("connected"));
    marketData.disconnect?.();
    expect(marketData.getConnectionState?.()).toBe("disconnected");
  });


  it("quotes the server's last tick so a symbol switch is primed", async () => {
    const { marketData } = setup();
    expect(await marketData.getQuote?.("EURUSD")).toEqual({
      symbol: "EURUSD",
      bid: 1.1,
      ask: 1.2,
      timestamp: START * 1000,
    });
    // An id the server does not know stays missing, never a zero quote.
    expect(await marketData.getQuote?.("XAUUSD")).toBeNull();
  });

  it("lets the server decide a timeframe the OANDA list lacks", async () => {
    // The adapter's own list is the OANDA one; Binance and Bybit serve more,
    // so a local gate would hide a valid chart (26.8).
    const { marketData } = setup();
    const candles = await marketData.getCandles({ symbol: "EURUSD", timeframe: "3m" });
    expect(candles.length).toBeGreaterThan(0);
    expect(fetch).toHaveBeenCalled();
  });

  it("reconnects at once, then 1 s, 2 s, 4 s, and resets on a healthy open", async () => {
    const { marketData } = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(FakeSocket.all[0]?.readyState).toBe(1));

    vi.useFakeTimers();
    // A microtask flush: the fake socket opens (and resets `attempt`) off the
    // constructor, and the close handler runs off `close()`.
    const settle = async () => {
      await Promise.resolve();
      await Promise.resolve();
    };

    // An unexpected close retries immediately, not after a full second.
    FakeSocket.all[0]!.close();
    await settle();
    await vi.advanceTimersByTimeAsync(0);
    await settle();
    expect(FakeSocket.all).toHaveLength(2);

    // Then 1 s, 2 s, 4 s.
    FakeSocket.all[1]!.close();
    await settle();
    await vi.advanceTimersByTimeAsync(999);
    await settle();
    expect(FakeSocket.all).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    await settle();
    expect(FakeSocket.all).toHaveLength(3);

    FakeSocket.all[2]!.close();
    await settle();
    await vi.advanceTimersByTimeAsync(2_000);
    await settle();
    expect(FakeSocket.all).toHaveLength(4);

    FakeSocket.all[3]!.close();
    await settle();
    await vi.advanceTimersByTimeAsync(4_000);
    await settle();
    expect(FakeSocket.all).toHaveLength(5);

    // Staying up past the healthy threshold resets the sequence: the next
    // close retries at once. A socket that dies sooner keeps backing off.
    await settle();
    await vi.advanceTimersByTimeAsync(5_000);
    FakeSocket.all[4]!.close();
    await settle();
    await vi.advanceTimersByTimeAsync(0);
    await settle();
    expect(FakeSocket.all).toHaveLength(6);
  });
});


runAdapterConformance("ocd-market-data", () => ({ marketData: setup().marketData }), { tickTimeoutMs: 2_000 });

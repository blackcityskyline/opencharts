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

  it("asks the server for interest, narrowing it when the terminal does", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(sockets[0]!.sent.length).toBeGreaterThan(0));

    const first = JSON.parse(sockets[0]!.sent[0]!) as { t: string; symbols: string[] };
    expect(first.t).toBe("interest");
    expect(first.symbols).toEqual(["EUR_USD", "XAU_USD"]);

    marketData.setSymbolInterest?.(["XAUUSD"]);
    const last = JSON.parse(sockets[0]!.sent.at(-1)!) as { symbols: string[] };
    expect(last.symbols).toEqual(["XAU_USD"]);
  });

  it("streams ticks in the terminal's symbol form", async () => {
    const { marketData, sockets } = setup();
    marketData.connect?.();
    const events: unknown[] = [];
    marketData.subscribe((event) => events.push(event));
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
    await vi.waitFor(() => expect(sockets[0]!.sent.length).toBeGreaterThan(0));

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

  it("reports the upstream state and reconnects after the socket drops", async () => {    const { marketData, sockets } = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(marketData.getConnectionState?.()).toBe("connected"));

    sockets[0]!.emit({ t: "state", oanda: "reconnecting" });
    expect(marketData.getConnectionState?.()).toBe("reconnecting");
    sockets[0]!.emit({ t: "state", oanda: "down" });
    expect(marketData.getConnectionState?.()).toBe("disconnected");

    sockets[0]!.close();
    await vi.waitFor(() =>
      expect(marketData.getConnectionState?.()).toBe("reconnecting"),
    );
    await vi.waitFor(() => expect(sockets).toHaveLength(2), { timeout: 3_000 });
    marketData.disconnect?.();
    expect(marketData.getConnectionState?.()).toBe("disconnected");
  });

  it("returns nothing for a timeframe the server does not serve", async () => {
    const { marketData } = setup();
    expect(await marketData.getCandles({ symbol: "EURUSD", timeframe: "3m" })).toEqual([]);
    expect(fetch).not.toHaveBeenCalled();
  });
});

runAdapterConformance("ocd-market-data", () => ({ marketData: setup().marketData }), { tickTimeoutMs: 2_000 });

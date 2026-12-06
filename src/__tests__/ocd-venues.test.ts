import { afterEach, describe, expect, it, vi } from "vitest";

import { runAdapterConformance } from "@/adapter/conformance";
import type { Candle, Symbol } from "@/services/schemas";
import {
  createOcdMarketData,
  fromServerSymbol,
  toServerSymbol,
} from "../../examples/ocd-adapter/ocd-adapter.ts";
import symbolsFixture from "../../server/fixtures/ocd-symbols-all-sources.json";

/**
 * Every venue behind one ocd (docs/ROADMAP.md → 25.9). The symbols come from a
 * fixture with OANDA, Binance and Bybit (spot and perpetuals); the conformance
 * suite runs on top of the same stub, so crypto ids survive the adapter.
 */

const SYMBOLS = symbolsFixture as Symbol[];
const PERP = "bybit:ETHUSDT.P";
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

const requested: string[] = [];

function stubFetch(): void {
  requested.length = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = new URL(typeof input === "string" ? input : input.toString(), "http://ocd.test");
      if (url.pathname === "/api/symbols") return json(SYMBOLS);
      if (url.pathname !== "/api/candles") return new Response(null, { status: 404 });
      const symbol = url.searchParams.get("symbol") ?? "";
      requested.push(symbol);
      if (symbol === "binance:BTCUSDT" && url.searchParams.get("timeframe") === "45m") {
        return new Response(
          JSON.stringify({
            error: {
              code: "unknown_timeframe",
              message: "unknown timeframe 45m for binance; accepted: 1m, 3m, 5m, 15m, 30m, 1h, 2h",
            },
          }),
          { status: 400, headers: { "content-type": "application/json" } },
        );
      }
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

class FakeSocket {
  static all: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;

  constructor(readonly url: string) {
    FakeSocket.all.push(this);
    queueMicrotask(() => {
      this.readyState = 1;
      this.onopen?.();
    });
  }

  send(data: string): void {
    this.sent.push(data);
    const message = JSON.parse(data) as { t?: string; symbols?: string[] };
    if (message.t !== "interest" || !message.symbols?.length) return;
    const symbol = message.symbols[message.symbols.length - 1]!;
    setTimeout(() => this.emit({ t: "tick", symbol, bid: 1424.3, ask: 1424.31, ts: START }), 0);
  }

  emit(message: unknown): void {
    this.onmessage?.({ data: JSON.stringify(message) });
  }

  close(): void {
    this.readyState = 3;
    queueMicrotask(() => this.onclose?.());
  }
}

function setup() {
  FakeSocket.all = [];
  stubFetch();
  vi.stubGlobal("WebSocket", FakeSocket);
  return createOcdMarketData("http://ocd.test");
}

describe("ocd crypto venues", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("keeps the venue prefix on server symbols and maps only OANDA names", () => {
    expect(toServerSymbol("EURUSD")).toBe("EUR_USD");
    expect(toServerSymbol(PERP)).toBe(PERP);
    expect(fromServerSymbol("EUR_USD")).toBe("EURUSD");
    expect(fromServerSymbol(PERP)).toBe(PERP);
  });

  it("serves every source with its venue and market", async () => {
    // The fixture is a `jq` extraction of a real box `/api/symbols` reply, so
    // the assertions are about what the reply carries, not a hand-made list.
    const symbols = await setup().getSymbols();
    const names = symbols.map((symbol) => symbol.name);
    expect(new Set(names).size).toBe(names.length);
    expect(symbols.map((symbol) => `${symbol.source}:${symbol.market}`)).toEqual(
      expect.arrayContaining(["oanda:fx", "binance:spot", "binance:perp", "bybit:spot", "bybit:perp"]),
    );
    expect(symbols.find((symbol) => symbol.name === PERP)?.market).toBe("perp");
    expect(symbols.find((symbol) => symbol.name === "binance:BTCUSDT")?.source).toBe("binance");
  });

  it("asks for crypto interest verbatim and streams the same id back", async () => {
    const marketData = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(FakeSocket.all[0]!.readyState).toBe(1));

    // Nothing is sent until the terminal says what it shows (26.3).
    expect(FakeSocket.all[0]!.sent).toEqual([]);

    const events: { symbol?: string }[] = [];
    marketData.subscribe((event) => events.push(event as { symbol?: string }));
    marketData.setSymbolInterest?.([PERP, "EURUSD"]);
    await vi.waitFor(() => expect(events.length).toBeGreaterThan(0));

    const interest = JSON.parse(FakeSocket.all[0]!.sent[0]!) as { symbols: string[] };
    expect(interest.symbols).toEqual([PERP, "EUR_USD"]);
    // The stub echoes the last interest symbol; the adapter maps it back to
    // the terminal's form, so a crypto id and an OANDA name both look native.
    expect(events[0]!.symbol).toBe("EURUSD");
  });

  it("requests candles by the terminal id and surfaces a refused timeframe", async () => {
    const marketData = setup();
    const candles = await marketData.getCandles({ symbol: PERP, timeframe: "15m", limit: 10 });
    expect(candles).toHaveLength(10);
    expect(requested).toContain(PERP);

    // The server names the venue and its own intervals; the adapter does not
    // turn that into a silently empty chart.
    await expect(
      marketData.getCandles({ symbol: "binance:BTCUSDT", timeframe: "45m" }),
    ).rejects.toThrow(/unknown timeframe 45m for binance/);
  });

  it("counts one live venue as a connected server", async () => {
    const marketData = setup();
    marketData.connect?.();
    await vi.waitFor(() => expect(marketData.getConnectionState?.()).toBe("connected"));

    FakeSocket.all[0]!.emit({
      t: "state",
      oanda: "down",
      sources: { "oanda:fx": "down", "bybit:perp": "connected" },
    });
    expect(marketData.getConnectionState?.()).toBe("connected");

    FakeSocket.all[0]!.emit({
      t: "state",
      oanda: "down",
      sources: { "oanda:fx": "down", "bybit:perp": "reconnecting" },
    });
    expect(marketData.getConnectionState?.()).toBe("reconnecting");
  });
});

runAdapterConformance(
  "ocd-venues",
  () => ({
    marketData: setup(),
    // The conformance suite only needs market data; storage and trading stay off.
  }),
  { symbol: PERP, tickTimeoutMs: 2_000 },
);

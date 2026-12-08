import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../server/fixtures/oanda.json";
import {
  createOandaMarketData,
  fromInstrument,
  instrumentCategory,
  oandaCandleToCandle,
  toEpochSeconds,
  toInstrument,
} from "../../examples/oanda-adapter/oanda-adapter.ts";

/**
 * Guards the two things that silently break the OANDA feed:
 *  - symbol mapping (OANDA renames instruments: EURUSD -> EUR_USD)
 *  - candle paging (sending `from` and `to` together over a wide window is a
 *    400 from OANDA, which the chart reports as an empty history)
 *
 * The cases live in `server/fixtures/oanda.json` and are also read by
 * `server/crates/ocd/tests/oanda.rs`, so the proxy and this adapter agree.
 */

const ACCOUNT_ENV = () => {
  vi.stubEnv("VITE_OANDA_TOKEN", "test-token");
  vi.stubEnv("VITE_OANDA_ACCOUNT_ID", "101-000-0000000-001");
};

describe("symbol mapping", () => {
  it("splits 6-letter pairs and respects the explicit map", () => {
    for (const { symbol, instrument } of fixture.symbols) {
      expect(toInstrument(symbol)).toBe(instrument);
    }
  });

  it("round-trips back to the terminal's symbol form", () => {
    for (const instrument of fixture.roundTrip) {
      expect(toInstrument(fromInstrument(instrument))).toBe(instrument);
    }
  });
});

describe("candle conversion", () => {
  it("truncates OANDA's nanoseconds to whole seconds", () => {
    for (const { rfc3339, seconds } of fixture.timestamps) {
      expect(toEpochSeconds(rfc3339)).toBe(seconds);
    }
  });

  it("keeps OHLC and volume as numbers", () => {
    for (const { raw, expected } of fixture.candles) {
      expect(oandaCandleToCandle(raw)).toEqual(expected);
    }
  });
});

describe("getCandles paging", () => {
  beforeEach(ACCOUNT_ENV);
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  const mockCandles = (rows: readonly unknown[]) => {
    const fetchMock = vi.fn(
      async (_input: RequestInfo | URL) =>
        new Response(JSON.stringify({ candles: rows }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    return fetchMock;
  };

  it("never asks OANDA for an unbounded from+to window", async () => {
    const { timeframe, limit, fromMs, toMs, rows, expect: wanted } = fixture.paging.scrollBack;
    const fetchMock = mockCandles(rows);
    const md = createOandaMarketData(["EURUSD"]);

    // A scroll-back request: both bounds set, window far wider than `count`.
    await md.getCandles({ symbol: "EURUSD", timeframe, limit, fromMs, toMs });

    const url = new URL(String(fetchMock.mock.calls[0]?.[0]));
    const q = url.searchParams;
    expect(url.pathname).toBe("/v3/instruments/EUR_USD/candles");
    expect(q.get("granularity")).toBe(wanted.granularity);
    expect(q.get("count")).toBe(wanted.count);
    expect(q.get("to") === null).toBe(!wanted.to);
    expect(q.get("from") === null).toBe(!wanted.from);
  });

  it("never asks for a `to` in the future", async () => {
    // An open session ends now, not at its nominal close: OANDA answers a
    // future `to` with 400 "Time is in the future" and replay never starts.
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-08T12:00:00Z"));
    const fetchMock = mockCandles([]);
    const md = createOandaMarketData(["EURUSD"]);

    await md.getCandles({
      symbol: "EURUSD",
      timeframe: "15m",
      limit: 100,
      toMs: Date.now() + 24 * 60 * 60 * 1000,
    });

    const to = new URL(String(fetchMock.mock.calls[0]?.[0])).searchParams.get("to");
    expect(to).not.toBeNull();
    expect(Date.parse(to!)).toBeLessThanOrEqual(Date.now());
    vi.useRealTimers();
  });

  it("trims the answer to the requested window, oldest first", async () => {
    const { timeframe, fromMs, toMs, rows, expectCloses } = fixture.paging.trim;
    const fetchMock = mockCandles(rows);
    const md = createOandaMarketData(["EURUSD"]);

    const bars = await md.getCandles({ symbol: "EURUSD", timeframe, fromMs, toMs });

    expect(bars.map((b) => b.close)).toEqual(expectCloses);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("returns nothing for a timeframe OANDA does not serve", async () => {
    const fetchMock = mockCandles([]);
    const md = createOandaMarketData(["EURUSD"]);
    expect(await md.getCandles({ symbol: "EURUSD", timeframe: fixture.paging.unsupported.timeframe })).toEqual([]);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

describe("instrument universe", () => {
  beforeEach(() => {
    ACCOUNT_ENV();
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ instruments: fixture.instruments }), { status: 200 }),
      ),
    );
  });
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  it("groups FX, metals, indices and commodities", () => {
    for (const { name, type, category } of fixture.categories) {
      expect(instrumentCategory({ name, type })).toBe(category);
    }
  });

  it("offers every instrument the account can trade, FX first", async () => {
    const md = createOandaMarketData();
    const symbols = await md.getSymbols();
    expect(symbols.map((s) => s.name)).toEqual(fixture.universe.names);
    expect(symbols.map((s) => s.category)).toEqual(fixture.universe.categories);
  });

  it("still honours an explicit symbol list", async () => {
    const md = createOandaMarketData(["EURUSD"]);
    expect((await md.getSymbols()).map((s) => s.name)).toEqual(["EURUSD"]);
  });
});

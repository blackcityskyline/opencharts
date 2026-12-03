import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
 */

const T0 = 1_704_067_200; // 2024-01-01T00:00:00Z, seconds

const candle = (offset: number, close: number) => ({
  time: new Date((T0 + offset) * 1000).toISOString().replace(/\.\d+Z$/, ".000000000Z"),
  volume: 10,
  complete: true,
  mid: { o: "1", h: "2", l: "0.5", c: String(close) },
});

describe("symbol mapping", () => {
  it("splits 6-letter pairs and respects the explicit map", () => {
    expect(toInstrument("EURUSD")).toBe("EUR_USD");
    expect(toInstrument("eurusd")).toBe("EUR_USD");
    expect(toInstrument("EUR_USD")).toBe("EUR_USD");
    expect(toInstrument("XAUUSD")).toBe("XAU_USD");
    expect(toInstrument("US30USD")).toBe("US30_USD");
  });

  it("round-trips back to the terminal's symbol form", () => {
    for (const s of ["EUR_USD", "XAU_USD", "US30_USD", "BTC_USD"]) {
      expect(toInstrument(fromInstrument(s))).toBe(s);
    }
  });
});

describe("candle conversion", () => {
  it("truncates OANDA's nanoseconds to whole seconds", () => {
    expect(toEpochSeconds("2024-01-01T00:00:00.000000000Z")).toBe(T0);
    expect(toEpochSeconds("2024-01-01T00:15:30.123456789Z")).toBe(T0 + 930);
  });

  it("keeps OHLC and volume as numbers", () => {
    expect(oandaCandleToCandle(candle(0, 1.25))).toEqual({
      time: T0,
      open: 1,
      high: 2,
      low: 0.5,
      close: 1.25,
      volume: 10,
    });
  });
});

describe("getCandles paging", () => {
  beforeEach(() => {
    vi.stubEnv("VITE_OANDA_TOKEN", "test-token");
    vi.stubEnv("VITE_OANDA_ACCOUNT_ID", "101-000-0000000-001");
  });
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  const mockCandles = (rows: ReturnType<typeof candle>[]) => {
    const fetchMock = vi.fn(
      async (_input: RequestInfo | URL) =>
        new Response(JSON.stringify({ candles: rows }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    return fetchMock;
  };

  it("never asks OANDA for an unbounded from+to window", async () => {
    const fetchMock = mockCandles([candle(0, 1.1)]);
    const md = createOandaMarketData(["EURUSD"]);

    // A scroll-back request: both bounds set, window far wider than `count`.
    await md.getCandles({
      symbol: "EURUSD",
      timeframe: "15m",
      limit: 500,
      fromMs: (T0 - 86400 * 400) * 1000,
      toMs: (T0 + 900) * 1000,
    });

    const url = new URL(String(fetchMock.mock.calls[0]?.[0]));
    const q = url.searchParams;
    expect(url.pathname).toBe("/v3/instruments/EUR_USD/candles");
    expect(q.get("granularity")).toBe("M15");
    expect(q.get("count")).toBe("500");
    expect(q.get("to")).not.toBeNull();
    expect(q.get("from")).toBeNull();
  });

  it("trims the answer to the requested window, oldest first", async () => {
    const fetchMock = mockCandles([candle(-900, 1.1), candle(0, 1.2), candle(900, 1.3)]);
    const md = createOandaMarketData(["EURUSD"]);

    const bars = await md.getCandles({
      symbol: "EURUSD",
      timeframe: "15m",
      fromMs: T0 * 1000,
      toMs: (T0 + 900) * 1000, // exclusive
    });

    expect(bars.map((b) => b.close)).toEqual([1.2]);
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("returns nothing for a timeframe OANDA does not serve", async () => {
    const fetchMock = mockCandles([]);
    const md = createOandaMarketData(["EURUSD"]);
    expect(await md.getCandles({ symbol: "EURUSD", timeframe: "3m" })).toEqual([]);
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

describe("instrument universe", () => {
  const instruments = [
    {
      name: "EUR_USD",
      type: "CURRENCY",
      displayName: "EUR/USD",
      displayPrecision: 5,
      marginRate: 0.02,
    },
    {
      name: "XAU_USD",
      type: "METAL",
      displayName: "Gold/USD",
      displayPrecision: 3,
      marginRate: 0.05,
    },
    {
      name: "NAS100_USD",
      type: "CFD",
      displayName: "US Nas 100",
      displayPrecision: 1,
      marginRate: 0.05,
    },
    {
      name: "BCO_USD",
      type: "CFD",
      displayName: "Brent Crude Oil",
      displayPrecision: 3,
      marginRate: 0.1,
    },
  ];

  beforeEach(() => {
    vi.stubEnv("VITE_OANDA_TOKEN", "test-token");
    vi.stubEnv("VITE_OANDA_ACCOUNT_ID", "101-000-0000000-001");
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ instruments }), { status: 200 }),
      ),
    );
  });
  afterEach(() => {
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
  });

  it("groups FX, metals, indices and commodities", () => {
    expect(instrumentCategory({ name: "EUR_USD", type: "CURRENCY" })).toBe("FOREX");
    expect(instrumentCategory({ name: "XAU_USD", type: "METAL" })).toBe("METALS");
    expect(instrumentCategory({ name: "NAS100_USD", type: "CFD" })).toBe("INDICES");
    expect(instrumentCategory({ name: "USB10Y_USD", type: "CFD" })).toBe("BONDS");
    expect(instrumentCategory({ name: "BCO_USD", type: "CFD" })).toBe("COMMODITIES");
  });

  it("offers every instrument the account can trade, FX first", async () => {
    const md = createOandaMarketData();
    const symbols = await md.getSymbols();
    expect(symbols.map((s) => s.name)).toEqual(["EURUSD", "NAS100USD", "XAUUSD", "BCOUSD"]);
    expect(symbols.map((s) => s.category)).toEqual([
      "FOREX",
      "INDICES",
      "METALS",
      "COMMODITIES",
    ]);
  });

  it("still honours an explicit symbol list", async () => {
    const md = createOandaMarketData(["EURUSD"]);
    expect((await md.getSymbols()).map((s) => s.name)).toEqual(["EURUSD"]);
  });
});

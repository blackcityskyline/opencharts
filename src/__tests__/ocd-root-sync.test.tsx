import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// The chart library needs a canvas and layout engine jsdom lacks; the terminal
// and the sync path under test are real, only the renderer is replaced.
vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const scale = () => ({ applyOptions: vi.fn(), width: () => 0, options: () => ({}) });
  const series = () => ({
    setData: vi.fn(),
    update: vi.fn(),
    applyOptions: vi.fn(),
    priceScale: scale,
    createPriceLine: vi.fn(() => ({})),
    removePriceLine: vi.fn(),
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
    setMarkers: vi.fn(),
    options: () => ({}),
  });
  const pane = () => ({
    setHeight: vi.fn(),
    setStretchFactor: vi.fn(),
    getHeight: () => 300,
    getHTMLElement: () => document.createElement("div"),
    getSeries: () => [],
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
    paneIndex: () => 0,
    moveTo: vi.fn(),
  });
  const chart = () => {
    const target = {
      addSeries: vi.fn(series),
      addPane: vi.fn(pane),
      removePane: vi.fn(),
      applyOptions: vi.fn(),
      options: () => ({}),
      panes: () => [pane()],
      priceScale: scale,
      chartElement: () => document.createElement("div"),
      remove: vi.fn(),
      resize: vi.fn(),
      subscribeClick: vi.fn(),
      unsubscribeClick: vi.fn(),
      subscribeCrosshairMove: vi.fn(),
      unsubscribeCrosshairMove: vi.fn(),
      subscribeDblClick: vi.fn(),
      unsubscribeDblClick: vi.fn(),
      timeScale: () => ({
        applyOptions: vi.fn(),
        width: () => 800,
        fitContent: vi.fn(),
        scrollToRealTime: vi.fn(),
        scrollToPosition: vi.fn(),
        setVisibleLogicalRange: vi.fn(),
        getVisibleLogicalRange: () => null,
        subscribeVisibleLogicalRangeChange: vi.fn(),
        subscribeVisibleTimeRangeChange: vi.fn(),
        unsubscribeVisibleTimeRangeChange: vi.fn(),
        getVisibleRange: () => null,
        setVisibleRange: vi.fn(),
        unsubscribeVisibleLogicalRangeChange: vi.fn(),
        timeToCoordinate: () => null,
        logicalToCoordinate: () => null,
        coordinateToLogical: () => null,
      }),
    };
    return new Proxy(target, {
      get: (object, property) =>
        property in object ? object[property as keyof typeof object] : vi.fn(),
    });
  };
  return {
    ...actual,
    createChart: vi.fn(chart),
    createSeriesMarkers: vi.fn(() => ({ setMarkers: vi.fn(), applyOptions: vi.fn() })),
    createTextWatermark: vi.fn(() => ({ applyOptions: vi.fn(), detach: vi.fn() })),
  };
});

/**
 * The real `Root` in an ocd build: the gate must pull the server's keys before
 * the terminal mounts, or device B keeps its stale copy forever (24.3).
 */

const A_INDICATORS = JSON.stringify([{ uid: "from-a", type: "TT_EMA", params: { length: 34 } }]);

const SYMBOL = {
  id: "EURUSD",
  name: "EURUSD",
  displayName: "EUR/USD",
  category: "FOREX",
  contractSize: 100_000,
  tickSize: 0.00001,
  tickValue: 1,
  marginPercent: 2,
  maxLeverage: 50,
  commission: 0,
  swapLong: 0,
  swapShort: 0,
  tradingHoursStart: null,
  tradingHoursEnd: null,
  isActive: true,
};

class FakeSocket {
  static all: FakeSocket[] = [];
  readyState = 0;
  sent: string[] = [];
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;

  constructor(readonly url: string) {
    FakeSocket.all.push(this);
    queueMicrotask(() => {
      this.readyState = 1;
      this.onopen?.({});
    });
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(): void {
    this.readyState = 3;
  }
}

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function stubServer(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(
        typeof input === "string" ? input : input.toString(),
        "http://ocd.test",
      );
      const method = init?.method ?? "GET";
      if (url.pathname === "/api/me") return json(200, { ok: true });
      if (url.pathname === "/api/symbols") return json(200, [SYMBOL]);
      if (url.pathname === "/api/candles") return json(200, []);
      if (url.pathname === "/api/kv") return json(200, [{ key: "oc_indicators", rev: 3 }]);
      if (url.pathname === "/api/kv/oc_indicators") {
        return method === "PUT"
          ? json(200, { rev: 4 })
          : json(200, { key: "oc_indicators", value: A_INDICATORS, rev: 3, updatedAt: 0 });
      }
      return json(200, {});
    }),
  );
}

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    },
  );
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }));
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.resetModules();
  FakeSocket.all = [];
  localStorage.clear();
});

describe("ocd root sync", () => {
  it("pulls the server's keys before the terminal reads them", { timeout: 30_000 }, async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubEnv("VITE_ADAPTER", "oanda");
    vi.stubGlobal("WebSocket", FakeSocket);
    stubServer();
    // Device B: an old local indicator set, no rev and no pull yet.
    localStorage.setItem(
      "oc_indicators",
      JSON.stringify([{ uid: "stale-b", type: "TT_KC" }]),
    );
    vi.resetModules();
    const { Root } = await import("@/Root");

    render(<Root />);

    // The terminal mounted with the server's list, not device B's copy.
    expect(
      await screen.findAllByText(/TT: EMA/, {}, { timeout: 10_000 }),
    ).not.toHaveLength(0);
    expect(localStorage.getItem("oc_indicators")).toContain("TT_EMA");
    expect(localStorage.getItem("oc_indicators")).not.toContain("TT_KC");
  });

  it(
    "subscribes the socket to the symbol the chart shows",
    { timeout: 30_000 },
    async () => {
      vi.stubEnv("VITE_OCD", "1");
      vi.stubEnv("VITE_ADAPTER", "oanda");
      vi.stubGlobal("WebSocket", FakeSocket);
      stubServer();
      vi.resetModules();
      const { Root } = await import("@/Root");

      render(<Root />);

      // The stub serves one instrument, so the chart settles on it and the
      // terminal must ask the server for that one — not for the whole venue.
      await vi.waitFor(
        () => {
          const interests = FakeSocket.all.flatMap((socket) =>
            socket.sent
              .map((text) => JSON.parse(text) as { t?: string; symbols?: string[] })
              .filter((message) => message.t === "interest"),
          );
          // The socket speaks the server's spelling; the chart shows EURUSD.
          expect(interests.at(-1)?.symbols).toEqual(["EUR_USD"]);
        },
        { timeout: 15_000 },
      );
      const all = FakeSocket.all.flatMap((socket) => socket.sent);
      expect(all.every((text) => (JSON.parse(text) as { t?: string }).t === "interest")).toBe(
        true,
      );
    },
  );
});

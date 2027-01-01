import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createOcdStorage } from "../../examples/ocd-adapter/ocd-storage.ts";

// The chart library needs a canvas and layout engine jsdom lacks; the terminal,
// the indicator context and the storage driver under test are real.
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
 * 37.1 — the indicator overwrite race.
 *
 * A fake ocd server records every PUT with its body and answers a `kv` event
 * after each one, exactly like the real server does. Adding an indicator must
 * produce exactly one PUT, carrying both the new and the old instances: a
 * writer that derives its payload from a snapshot taken before the kv event
 * sends the previous list back with a newer revision.
 */

const OLD = { uid: "from-a", type: "TT_EMA", params: { length: 34 } };
const OLD_JSON = JSON.stringify([OLD]);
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

interface Put {
  value: string;
  baseRev?: number;
}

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

const server = {
  rev: 3,
  value: OLD_JSON,
  puts: [] as Put[],
  gets: 0,
};

function announce(): void {
  for (const socket of FakeSocket.all) {
    socket.onmessage?.({
      data: JSON.stringify({ t: "kv", key: "oc_indicators", rev: server.rev }),
    });
  }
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
      if (url.pathname === "/api/me") return json(200, { ok: true, auth: "network" });
      if (url.pathname === "/api/symbols") return json(200, [SYMBOL]);
      if (url.pathname === "/api/candles") return json(200, []);
      if (url.pathname === "/api/kv") return json(200, [{ key: "oc_indicators" }]);
      if (url.pathname === "/api/kv/oc_indicators") {
        if (method === "PUT") {
          const body = JSON.parse(String(init?.body ?? "{}")) as Put;
          server.puts.push(body);
          if (body.baseRev != null && body.baseRev !== server.rev) {
            return json(409, {
              error: { code: "conflict", message: "baseRev is stale" },
              current: { key: "oc_indicators", value: server.value, rev: server.rev },
            });
          }
          server.value = body.value;
          server.rev += 1;
          queueMicrotask(announce);
          return json(200, { rev: server.rev });
        }
        server.gets += 1;
        return json(200, {
          key: "oc_indicators",
          value: server.value,
          rev: server.rev,
          updatedAt: 0,
        });
      }
      return json(200, {});
    }),
  );
}

const values = () => server.puts.map((put) => put.value);

beforeEach(() => {
  server.rev = 3;
  server.value = OLD_JSON;
  server.puts = [];
  server.gets = 0;
  stubServer();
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

describe("an added indicator is never overwritten", () => {
  it(
    "writes the new list once and never a list without it",
    { timeout: 15_000 },
    async () => {
      vi.stubEnv("VITE_OCD", "1");
      vi.stubEnv("VITE_ADAPTER", "oanda");
      vi.stubGlobal("WebSocket", FakeSocket);
      // A device that already synced this key: the value and its revision are
      // cached, so its writes carry baseRev 3.
      localStorage.setItem("oc_indicators", OLD_JSON);
      localStorage.setItem("ocd.rev:oc_indicators", "3");
      localStorage.setItem("ocd.uploaded", "1");
      vi.resetModules();
      const { Root } = await import("@/Root");

      render(<Root />);

      const menu = await screen.findByRole(
        "button",
        { name: "Indicators and templates" },
        { timeout: 5_000 },
      );
      const getsBefore = server.gets;
      fireEvent.click(menu);
      fireEvent.click(await screen.findByText("Simple Moving Average", {}, { timeout: 5_000 }));

      // Wait for the PUT, then for the kv echo to fetch the key back: after
      // that round trip any stale writer queued behind the click has fired.
      await vi.waitFor(() => expect(server.puts.length).toBeGreaterThan(0), {
        timeout: 5_000,
      });
      await vi.waitFor(() => expect(server.gets).toBeGreaterThan(getsBefore), {
        timeout: 5_000,
      });
      await Promise.resolve();

      const sent = values();
      expect(sent.some((value) => value.includes("SMA"))).toBe(true);
      // Never a PUT whose body lacks the instance just added.
      for (const value of sent) {
        expect(value, "a PUT lost the new indicator").toContain("SMA");
      }
      expect(sent, "exactly one write for one click").toHaveLength(1);
      for (const value of sent) {
        // The stored shape drops the runtime uid; the type is the identity.
        expect(value).toContain("TT_EMA");
      }
      expect(server.value).toContain("SMA");
      expect(server.value).toContain("TT_EMA");
    },
  );
});

describe("two tabs", () => {
  it("keep both indicators when each adds one within 300 ms", async () => {
    const key = "oc_indicators";
    const old = { uid: "old", type: "TT_EMA", params: { length1: 20 } };
    server.value = JSON.stringify([old]);
    server.rev = 3;

    const tabA = createOcdStorage();
    const tabB = createOcdStorage();
    // Both tabs mounted and pulled the same list before either clicked.
    await tabA.get(key);
    expect(await tabB.get(key)).toContain("old");

    await tabA.set(
      key,
      JSON.stringify([old, { uid: "from-a", type: "SMA", params: { period: 20 } }]),
    );

    // Tab B still knows rev 3 and the list as it was before A's click.
    localStorage.setItem(`ocd.rev:${key}`, "3");
    localStorage.setItem(`ocd.cache:${key}`, JSON.stringify([old]));
    await tabB.set(
      key,
      JSON.stringify([old, { uid: "from-b", type: "RSI", params: { period: 14 } }]),
    );

    // The 409 re-read and re-applied B's change instead of dropping it.
    const saved = JSON.parse(server.value) as Array<{ uid: string }>;
    expect(saved.map((row) => row.uid)).toEqual(["old", "from-a", "from-b"]);
    expect(server.rev).toBe(5);
  });
});

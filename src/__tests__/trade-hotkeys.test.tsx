import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TradeHotkeys } from "@/components/trading/TradeHotkeys";
import { dispatchKey, resetCommands } from "@/lib/commands";
import { getTradeConfirm, subscribeTradeConfirm } from "@/lib/trade-confirm";
import { readTradingPrefs, writeTradingPrefs } from "@/lib/trading-prefs";
import type { TradingState, TradingStore } from "@/lib/trading-store";
import { clearUnprotectedFills, getUnprotectedFills } from "@/lib/trade-actions";
import { settingsSync } from "@/lib/settings-sync";
import { useTradingStore } from "@/services/store";
import { toast } from "@/services/toast";

/**
 * The trade hotkeys on a fake store (61.4): every command must reach the route
 * it names, the confirmation must gate only the real account, and a held key
 * must not place a second order.
 */

const PAPER = {
  id: "paper",
  label: "Paper",
  platform: "paper",
  mode: "demo",
  groupName: "",
  tags: [],
  tradingEnabled: true,
};
const LIVE = { ...PAPER, id: "live", label: "Live", platform: "oanda", mode: "live" };

function state(overrides: Partial<TradingState> = {}): TradingState {
  return {
    accounts: [PAPER],
    selected: ["paper"],
    positions: {},
    orders: {},
    balances: {},
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
    ...overrides,
  };
}

function position(overrides: Record<string, unknown> = {}) {
  return {
    id: "p1",
    accountId: "paper",
    symbol: "EURUSD",
    side: "long",
    lots: 2,
    entry: 1.1,
    stop: 1.09,
    take: null,
    openedAt: 0,
    confirmed: true,
    ...overrides,
  };
}

function fakeStore(value: TradingState) {
  const resync = vi.fn(async () => undefined);
  const store = {
    getState: () => value,
    subscribe: () => () => undefined,
    resync,
  } as unknown as Pick<TradingStore, "getState" | "subscribe"> & { resync: typeof resync };
  return store;
}

function renderHotkeys(store: ReturnType<typeof fakeStore>, symbol = "EURUSD") {
  return render(<TradeHotkeys symbol={symbol} store={store} />);
}

/** One key press, with the microtasks its command started. */
async function press(key: string, shift = false) {
  let consumed = false;
  await act(async () => {
    consumed = dispatchKey(new KeyboardEvent("keydown", { key, shiftKey: shift }));
  });
  await act(async () => undefined);
  return consumed;
}

interface Call {
  url: string;
  method: string;
  body: Record<string, unknown> | null;
  account: string | null;
}

function stubFetch(): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init: RequestInit = {}) => {
      calls.push({
        url: input,
        method: init.method ?? "GET",
        body: init.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : null,
        account: new Headers(init.headers).get("x-ocd-account"),
      });
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }),
  );
  return calls;
}

beforeEach(() => {
  settingsSync.setEnabled(false);
  localStorage.clear();
  clearUnprotectedFills();
  resetCommands();
  writeTradingPrefs({ enabled: true, riskMode: "percent", riskValue: 1, partialPct: 50 });
});

afterEach(() => {
  cleanup();
  clearUnprotectedFills();
  resetCommands();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  localStorage.clear();
  settingsSync.setEnabled(true);
});

describe("trade hotkeys", () => {
  it("closes only the current symbol, whole or half", async () => {
    const calls = stubFetch();
    const store = fakeStore(
      state({
        positions: {
          paper: [
            position(),
            position({ id: "p2", symbol: "GBPUSD" }),
          ],
        },
      }),
    );
    renderHotkeys(store);

    expect(await press("c")).toBe(true);
    expect(calls.map((call) => call.url)).toEqual(["/api/trading/positions/p1/close"]);
    expect(calls[0]!.account).toBe("paper");
    expect(calls[0]!.body).toEqual({ idempotencyKey: expect.any(String) });

    calls.length = 0;
    expect(await press("C", true)).toBe(true);
    expect(calls[0]!.body).toEqual({ lots: 1, idempotencyKey: expect.any(String) });
  });

  it("moves the stop to break-even and cancels the symbol's working orders", async () => {
    const calls = stubFetch();
    const store = fakeStore(
      state({
        positions: { paper: [position()] },
        orders: {
          paper: [
            {
              id: "o1",
              accountId: "paper",
              symbol: "EURUSD",
              side: "buy",
              kind: "limit",
              lots: 1,
              price: 1.2,
              stop: null,
              take: null,
              status: "working",
              confirmed: true,
            },
          ],
        },
      }),
    );
    renderHotkeys(store);

    await press("b");
    expect(calls[0]).toMatchObject({
      url: "/api/trading/orders/p1",
      method: "PATCH",
      body: { stop: 1.1 },
    });

    calls.length = 0;
    await press("x");
    expect(calls[0]).toMatchObject({ url: "/api/trading/orders/o1", method: "DELETE" });
  });

  it("reverses with the same lots, an idempotency key and a mirrored stop", async () => {
    const calls = stubFetch();
    renderHotkeys(fakeStore(state({ positions: { paper: [position()] } })));

    await press("r");

    expect(calls[0]!.url).toBe("/api/trading/positions/p1/close");
    const order = calls[1]!;
    expect(order.url).toBe("/api/trading/orders");
    expect(order.body).toMatchObject({ symbol: "EURUSD", side: "sell", kind: "market", lots: 2 });
    expect(order.body!.stop as number).toBeCloseTo(1.11, 6);
    expect(String(order.body!.idempotencyKey)).toMatch(/^[^:]+:.+$/);
  });

  it("retries a failed reverse order with the same key without closing twice", async () => {
    const calls: Call[] = [];
    let orderCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string, init: RequestInit = {}) => {
        const url = String(input);
        calls.push({
          url,
          method: init.method ?? "GET",
          body: init.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : null,
          account: new Headers(init.headers).get("x-ocd-account"),
        });
        if (url.endsWith("/api/trading/orders") && init.method === "POST") {
          orderCalls += 1;
          if (orderCalls === 1) {
            return new Response(JSON.stringify({ error: { message: "try again" } }), {
              status: 503,
              headers: { "content-type": "application/json" },
            });
          }
        }
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    renderHotkeys(fakeStore(state({ positions: { paper: [position()] } })));

    await press("r");
    await press("r");

    const closes = calls.filter((call) => call.url.endsWith("/api/trading/positions/p1/close"));
    const orders = calls.filter((call) => call.url.endsWith("/api/trading/orders"));
    expect(closes).toHaveLength(1);
    expect(orders).toHaveLength(2);
    expect(String(orders[0]!.body!.idempotencyKey).length).toBeLessThanOrEqual(50);
    expect(orders[1]!.body!.idempotencyKey).toBe(orders[0]!.body!.idempotencyKey);
  });

  it("warns and offers actions when a reverse fills without protection", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string) => {
        if (String(input).endsWith("/api/trading/orders")) {
          return new Response(
            JSON.stringify({
              order: {
                order_id: "7100",
                status: "filled",
                position_id: "9300",
                warning: "open without protection",
                warning_reason: "the stop is too close",
              },
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    const toasts: Array<{ type: string; title: string; message: string }> = [];
    const off = toast.subscribe((item) => toasts.push(item));
    try {
      renderHotkeys(fakeStore(state({ positions: { paper: [position()] } })));
      await press("r");
      expect(
        toasts.some(
          (item) =>
            item.type === "warning" &&
            /open without protection/i.test(`${item.title} ${item.message}`),
        ),
      ).toBe(true);
      expect(getUnprotectedFills().map((row) => row.positionId)).toEqual(["9300"]);
    } finally {
      off();
    }
  });

  it("flattens every position of the selected accounts at once on paper", async () => {
    const calls = stubFetch();
    const store = fakeStore(
      state({
        positions: { paper: [position(), position({ id: "p3", symbol: "GBPUSD" })] },
      }),
    );
    renderHotkeys(store);

    await press("F", true);
    expect(getTradeConfirm()).toBeNull();
    expect(calls.map((call) => call.url)).toEqual([
      "/api/trading/positions/p1/close",
      "/api/trading/positions/p3/close",
    ]);
  });

  it("asks once on a real account, and the ask expires in three seconds", async () => {
    vi.useFakeTimers();
    const calls = stubFetch();
    const store = fakeStore(state({ accounts: [LIVE], selected: ["live"], positions: { live: [position({ accountId: "live" })] } }));
    renderHotkeys(store);

    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "F", shiftKey: true }));
    });
    expect(getTradeConfirm()?.label).toMatch(/flatten/i);
    expect(calls).toHaveLength(0);

    // Enter confirms within the window.
    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "Enter" }));
    });
    await act(async () => undefined);
    expect(calls.map((call) => call.url)).toEqual(["/api/trading/positions/p1/close"]);

    calls.length = 0;
    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "r" }));
    });
    expect(getTradeConfirm()).not.toBeNull();
    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(getTradeConfirm()).toBeNull();
    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "Enter" }));
    });
    expect(calls).toHaveLength(0);
  });

  it("treats a sell-side position as short when reversing", async () => {
    const calls = stubFetch();
    renderHotkeys(
      fakeStore(
        state({
          positions: { paper: [position({ side: "sell", entry: 1.1, stop: 1.12 })] },
        }),
      ),
    );

    await press("r");
    const order = calls[1]!;
    expect(order.body).toMatchObject({ symbol: "EURUSD", side: "buy", lots: 2 });
  });

  it("falls back to the default share when partialPct is out of range", async () => {
    writeTradingPrefs({ partialPct: 150 });
    expect(readTradingPrefs().partialPct).toBe(50);

    const calls = stubFetch();
    renderHotkeys(fakeStore(state({ positions: { paper: [position()] } })));

    await press("C", true);
    expect(calls[0]!.body).toEqual({ lots: 1, idempotencyKey: expect.any(String) });
  });

  it("steps the risk value and writes it down", async () => {
    const store = fakeStore(state());
    renderHotkeys(store);
    await press("]");
    expect(JSON.parse(localStorage.getItem("oc_trading_prefs")!).riskValue).toBe(1.5);
    await press("[");
    await press("[");
    expect(JSON.parse(localStorage.getItem("oc_trading_prefs")!).riskValue).toBe(0.5);
  });

  it("does nothing while trading is off", async () => {
    const calls = stubFetch();
    writeTradingPrefs({ enabled: false });
    renderHotkeys(fakeStore(state({ positions: { paper: [position()] } })));
    await press("c");
    expect(calls).toHaveLength(0);
  });
});

describe("a held key", () => {
  it("does not repeat a command", () => {
    resetCommands();
    const run = vi.fn();
    const store = fakeStore(state({ positions: { paper: [position()] } }));
    renderHotkeys(store);
    // The dispatcher reads the registry; a repeat event is ignored for every
    // command, which is what keeps a held `c` from closing twice.
    const repeat = (key: string) =>
      dispatchKey(new KeyboardEvent("keydown", { key, repeat: true }));
    expect(repeat("c")).toBe(false);
    void run;
  });

  it("does nothing while replay is active", async () => {
    const calls = stubFetch();
    const store = fakeStore(state({ positions: { paper: [position()] } }));
    useTradingStore.setState({ isReplaying: true });
    renderHotkeys(store);
    try {
      await press("c");
      expect(calls).toEqual([]);
    } finally {
      useTradingStore.setState({ isReplaying: false });
    }
  });
});

/** The bar subscribes; this keeps the import honest for the confirm window. */
export const __confirmWindow = subscribeTradeConfirm;

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTradingStore, type TradingState, type TradingStore } from "@/lib/trading-store";

class FakeSocket {
  static created: FakeSocket[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(readonly url: string) {
    FakeSocket.created.push(this);
  }

  open(): void {
    this.onopen?.();
  }

  emit(message: unknown): void {
    this.onmessage?.({ data: JSON.stringify(message) });
  }

  drop(): void {
    this.onclose?.({ code: 1006 });
  }

  close(): void {}
}

interface Server {
  accounts: unknown[];
  positions: Record<string, unknown[]>;
  orders: Record<string, unknown[]>;
  balances: Record<string, unknown>;
}

function fakeFetch(server: Server): typeof fetch {
  return vi.fn(async (input: string | URL | Request) => {
    const url = typeof input === "string" ? input : input.toString();
    const respond = (body: unknown) =>
      new Response(JSON.stringify(body), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    if (url.endsWith("/api/accounts")) return respond(server.accounts);
    const match = /\/trading\/accounts\/([^/]+)\/(positions|orders|balance)$/.exec(url);
    if (match) {
      const id = decodeURIComponent(match[1]!);
      if (match[2] === "positions") return respond({ positions: server.positions[id] ?? [] });
      if (match[2] === "orders") return respond({ orders: server.orders[id] ?? [] });
      return respond({ balance: server.balances[id] ?? {} });
    }
    return new Response(JSON.stringify({ error: { message: "unexpected" } }), { status: 404 });
  }) as unknown as typeof fetch;
}

const POSITION = {
  id: "p1",
  symbol: "EURUSD",
  side: "buy",
  lots: 0.5,
  entry: 1.1,
  stop: 1.09,
  take: 1.12,
  opened_at: 1_000,
};

let store: TradingStore | undefined;

function server(): Server {
  return {
    accounts: [
      { id: "acc1", label: "One", platform: "paper", mode: "demo", groupName: "A", tradingEnabled: true },
      { id: "acc2", label: "Two", platform: "paper", mode: "demo", groupName: "A", tradingEnabled: true },
      { id: "acc3", label: "Three", platform: "paper", mode: "demo", groupName: "B", tradingEnabled: false },
    ],
    positions: { acc1: [POSITION], acc2: [], acc3: [] },
    orders: { acc1: [], acc2: [], acc3: [] },
    balances: { acc1: { balance: 10_000, equity: 10_050, margin_used: 1_000, free_margin: 9_050 } },
  };
}

async function settle(): Promise<void> {
  await vi.advanceTimersByTimeAsync(0);
}

async function connected(state: Server, selected: string[]): Promise<FakeSocket> {
  vi.stubGlobal("fetch", fakeFetch(state));
  vi.stubGlobal("WebSocket", FakeSocket);
  store = createTradingStore("");
  store.select(selected);
  await store.start();
  await settle();
  const socket = FakeSocket.created.at(-1)!;
  socket.open();
  await settle();
  return socket;
}

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  FakeSocket.created = [];
});

afterEach(() => {
  store?.stop();
  store = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("trading store", () => {
  it("reads positions, orders and balances back from the server", async () => {
    await connected(server(), ["acc1"]);
    const state = store!.getState();
    expect(state.accounts).toHaveLength(3);
    // The server's AccountView is camelCase (accounts.rs → AccountView).
    expect(state.accounts[0]).toMatchObject({ groupName: "A", tradingEnabled: true });
    expect(state.accounts[2]).toMatchObject({ groupName: "B", tradingEnabled: false });
    expect(state.positions.acc1).toEqual([
      {
        id: "p1",
        accountId: "acc1",
        symbol: "EURUSD",
        side: "buy",
        lots: 0.5,
        entry: 1.1,
        stop: 1.09,
        take: 1.12,
        openedAt: 1_000,
        confirmed: true,
      },
    ]);
    expect(state.balances.acc1!.balance).toBe(10_000);
    expect(state.connected).toBe(true);
    expect(state.lastSync).not.toBeNull();
  });

  it("applies a trade event as unconfirmed and confirms it on the resync", async () => {
    const state = server();
    const socket = await connected(state, ["acc1"]);

    socket.emit({
      t: "trade",
      account: "acc1",
      event: {
        type: "filled",
        order_id: "o2",
        position_id: "p2",
        symbol: "GBPUSD",
        side: "sell",
        price: 1.27,
        lots: 0.25,
        ts: 2_000,
      },
    });

    let rows = store!.getState().positions.acc1!;
    expect(rows).toHaveLength(2);
    expect(rows[1]).toMatchObject({ id: "p2", symbol: "GBPUSD", side: "sell", lots: 0.25 });
    expect(rows[1]!.confirmed).toBe(false);

    // The server is the truth; the resync after the event confirms the row and
    // fills in what the event never carried.
    state.positions.acc1 = [POSITION, { ...POSITION, id: "p2", symbol: "GBPUSD", side: "sell", lots: 0.25, stop: 1.28, take: 1.25 }];
    await vi.advanceTimersByTimeAsync(300);

    rows = store!.getState().positions.acc1!;
    expect(rows).toHaveLength(2);
    expect(rows[1]).toMatchObject({ id: "p2", stop: 1.28, confirmed: true });
  });

  it("repairs an event missed while the socket was down on reconnect", async () => {
    const state = server();
    const socket = await connected(state, ["acc1"]);
    expect(store!.getState().positions.acc1).toHaveLength(1);

    // A fill happened with no socket listening at all.
    state.positions.acc1 = [POSITION, { ...POSITION, id: "p2", symbol: "GBPUSD" }];
    socket.drop();
    expect(store!.getState().connected).toBe(false);
    expect(store!.getState().positions.acc1).toHaveLength(1);

    await vi.advanceTimersByTimeAsync(3_000);
    const again = FakeSocket.created.at(-1)!;
    expect(again).not.toBe(socket);
    again.open();
    await settle();

    const rows = store!.getState().positions.acc1!;
    expect(rows).toHaveLength(2);
    expect(rows.every((row) => row.confirmed)).toBe(true);
  });

  it("drops a stored selection whose account no longer exists", async () => {
    const state = server();
    vi.stubGlobal("fetch", fakeFetch(state));
    vi.stubGlobal("WebSocket", FakeSocket);
    localStorage.setItem("oc_trading_selection", JSON.stringify(["deleted-account"]));
    store = createTradingStore("");
    await store.start();
    await settle();
    expect(store.getState().selected).toEqual(["acc1"]);
    expect(JSON.parse(localStorage.getItem("oc_trading_selection")!)).toEqual(["acc1"]);
  });

  it("keeps reading snake_case account rows from older servers", async () => {
    const state = server();
    state.accounts = [
      { id: "old", label: "Old", platform: "paper", mode: "demo", group_name: "Legacy", trading_enabled: true },
    ];
    await connected(state, ["old"]);
    expect(store!.getState().accounts[0]).toMatchObject({
      groupName: "Legacy",
      tradingEnabled: true,
    });
  });

  it("keeps one, a group or several accounts and persists the choice", async () => {
    await connected(server(), ["acc1"]);
    expect(store!.getState().selected).toEqual(["acc1"]);

    store!.selectGroup("A");
    expect(store!.getState().selected).toEqual(["acc1", "acc2"]);

    store!.select(["acc3", "acc1", "acc3"]);
    expect(store!.getState().selected).toEqual(["acc3", "acc1"]);

    // A reload starts with the same selection.
    store!.stop();
    store = createTradingStore("");
    expect(store.getState().selected).toEqual(["acc3", "acc1"]);
  });

  it("ignores trade events for accounts nobody selected", async () => {
    const socket = await connected(server(), ["acc1"]);
    socket.emit({
      t: "trade",
      account: "acc2",
      event: { type: "filled", position_id: "x", symbol: "EURUSD", side: "buy", price: 1.1, lots: 1, ts: 1 },
    });
    expect(store!.getState().positions.acc2).toBeUndefined();
  });

  it("77.1 lists broker accounts only in the ocd build and keeps their status", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const state = server();
    state.accounts = [
      ...state.accounts,
      {
        id: "ct1",
        label: "cTrader demo",
        platform: "ctrader",
        mode: "demo",
        tradingEnabled: true,
        status: "connected",
        statusReason: "",
      },
      {
        id: "ct2",
        label: "cTrader unlinked",
        platform: "ctrader",
        mode: "demo",
        tradingEnabled: true,
        status: "unlinked",
        statusReason: "cTrader is not linked",
      },
    ];
    await connected(state, ["ct1"]);
    const view = store!.getState();
    expect(view.accounts.map((account) => account.id)).toEqual(["ct1", "ct2"]);
    expect(view.accounts[0]).toMatchObject({ status: "connected" });
    const unlinked = view.accounts[1] as unknown as { status?: string; statusReason?: string };
    expect(unlinked).toMatchObject({ status: "unlinked", statusReason: "cTrader is not linked" });
  });

  it("77.1 isolates one unreachable account and keeps the other account's rows", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const state = server();
    state.accounts = state.accounts.map((row) => ({
      ...(row as Record<string, unknown>),
      platform: "ctrader",
    }));
    const base = fakeFetch(state);
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input.toString();
        if (url.includes("/trading/accounts/acc1/positions")) {
          return new Response(JSON.stringify({ error: { message: "venue down" } }), { status: 503 });
        }
        return base(input as never, init);
      }) as unknown as typeof fetch,
    );
    vi.stubGlobal("WebSocket", FakeSocket);
    store = createTradingStore("");
    store.select(["acc1", "acc2"]);
    await store.start();
    await settle();
    const socket = FakeSocket.created.at(-1)!;
    socket.open();
    await settle();
    const view = store!.getState() as unknown as TradingState & {
      accountErrors?: Record<string, string>;
    };
    expect(view.positions.acc2).toEqual([]);
    expect(view.accountErrors?.acc1).toBe("venue down");
  });

  it("77.1 polls the selected broker account every 2-3 s while visible", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const state = server();
    state.accounts = state.accounts.map((row) => ({
      ...(row as Record<string, unknown>),
      platform: "ctrader",
    }));
    state.positions.acc1 = [];
    const socket = await connected(state, ["acc1"]);
    expect(socket).toBeTruthy();
    expect(store!.getState().positions.acc1).toEqual([]);
    state.positions.acc1 = [POSITION];
    await vi.advanceTimersByTimeAsync(2_500);
    expect(store!.getState().positions.acc1).toHaveLength(1);
  });
});

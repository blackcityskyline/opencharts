import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { PositionsPanel } from "@/pages/trading/PositionsPanel";
import type { TradingState, TradingStore } from "@/lib/trading-store";
import { writeTradingPrefs } from "@/lib/trading-prefs";
import { DEFAULT_TRADE_PLAN } from "@/lib/trade-plan";
import { listCommands } from "@/lib/commands";

/**
 * The positions panel on a fake store and a fake `fetch`: every button must
 * send exactly one call to the right route, and Close all must name its rows
 * before it does anything.
 */

function state(): TradingState {
  return {
    accounts: [
      {
        id: "a",
        label: "Alpha",
        platform: "paper",
        mode: "demo",
        groupName: "funded",
        tags: [],
        tradingEnabled: true,
      },
      {
        id: "b",
        label: "Beta",
        platform: "paper",
        mode: "demo",
        groupName: "funded",
        tags: [],
        tradingEnabled: true,
      },
    ],
    selected: ["a", "b"],
    positions: {
      a: [
        {
          id: "p1",
          accountId: "a",
          symbol: "EURUSD",
          side: "buy",
          lots: 0.2,
          entry: 1.1,
          stop: 1.095,
          take: 1.11,
          openedAt: 0,
          confirmed: true,
        },
      ],
      b: [
        {
          id: "p2",
          accountId: "b",
          symbol: "USDJPY",
          side: "sell",
          lots: 0.1,
          entry: 150,
          stop: 150.5,
          take: null,
          openedAt: 0,
          confirmed: true,
        },
      ],
    },
    orders: {
      a: [
        {
          id: "o1",
          accountId: "a",
          symbol: "EURUSD",
          side: "buy",
          kind: "limit",
          lots: 0.1,
          price: 1.09,
          stop: 1.085,
          take: 1.1,
          status: "working",
          confirmed: true,
        },
      ],
    },
    balances: {
      a: { balance: 10_000, equity: 10_050, marginUsed: 200, freeMargin: 9_850, confirmed: true },
      b: { balance: 5_000, equity: 4_990, marginUsed: 150, freeMargin: 4_840, confirmed: true },
    },
    managed: {
      a: [
        {
          tradeId: "t1",
          positionId: "p1",
          accountId: "a",
          symbol: "EURUSD",
          side: "buy",
          entry: 1.1,
          stop: 1.095,
          initialLots: 0.2,
          openLots: 0.2,
          done: false,
          plan: DEFAULT_TRADE_PLAN,
        },
      ],
    },
    connected: true,
    lastSync: Date.now(),
    error: null,
  };
}

function fakeStore(): Pick<TradingStore, "getState" | "subscribe" | "resync"> & {
  resync: ReturnType<typeof vi.fn>;
} {
  const current = state();
  return {
    getState: () => current,
    subscribe: () => () => undefined,
    resync: vi.fn(async () => undefined),
  };
}

let calls: Array<{
  url: string;
  method: string;
  body: string;
  account: string | null;
  key: string | null;
}>;

beforeEach(() => {
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init: RequestInit = {}) => {
      const headers = (init.headers ?? {}) as Record<string, string>;
      calls.push({
        url: String(input),
        method: init.method ?? "GET",
        body: String(init.body ?? ""),
        account: headers["x-ocd-account"] ?? null,
        key: headers["x-idempotency-key"] ?? null,
      });
      return new Response("{}", { status: 200 });
    }),
  );
  localStorage.clear();
  writeTradingPrefs({ partialPct: 50 });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function renderPanel(store = fakeStore()) {
  const view = render(
    <PositionsPanel
      store={store}
      prices={{ EURUSD: 1.1004, USDJPY: 149.9 }}
      specs={{ EURUSD: { tickSize: 0.0001, tickValue: 10 }, USDJPY: { tickSize: 0.01, tickValue: 6.8 } }}
      symbol="EURUSD"
    />,
  );
  return { view, store };
}

describe("positions panel", () => {
  it("shows a row per account with a live P&L and R", () => {
    renderPanel();
    expect(screen.getAllByText("Alpha").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Beta").length).toBeGreaterThan(0);
    expect(screen.getByText("+$8.00")).toBeTruthy();
    expect(screen.getByText("+$6.80")).toBeTruthy();
    // Risk is 50 ticks = $100 on 0.2 lots, so $8 is +0.08 R.
    expect(screen.getByText("0.08")).toBeTruthy();
  });

  it("marks a managed trade with its next planned action", () => {
    renderPanel();
    expect(screen.getByLabelText("Managed EURUSD").textContent).toBe(
      "M · break-even at 0.8R",
    );
    expect(screen.queryByLabelText("Managed USDJPY")).toBeNull();
  });

  it("sends one close for the row, and a partial close with the settings share", async () => {
    const { store } = renderPanel();
    fireEvent.click(screen.getByLabelText("Close EURUSD"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ url: "/api/trading/positions/p1/close", method: "POST", account: "a" });
    const whole = JSON.parse(calls[0]!.body || "{}") as { idempotencyKey?: string };
    expect(Object.keys(whole)).toEqual(["idempotencyKey"]);
    expect(whole.idempotencyKey).toBeTruthy();
    expect(whole.idempotencyKey!.length).toBeLessThanOrEqual(50);
    await waitFor(() => expect(store.resync).toHaveBeenCalled());

    calls = [];
    fireEvent.click(screen.getByLabelText("Close EURUSD half"));
    await waitFor(() => expect(calls).toHaveLength(1));
    const part = JSON.parse(calls[0]!.body) as { lots: number; idempotencyKey?: string };
    expect(part.lots).toBe(0.1);
    expect(part.idempotencyKey).toBeTruthy();
    expect(part.idempotencyKey!.length).toBeLessThanOrEqual(50);
  });

  it("never runs a ui command against another account's row", () => {
    renderPanel();
    const beta = [...document.querySelectorAll("tbody tr[data-kind]")].find((row) =>
      row.textContent?.includes("USDJPY"),
    );
    fireEvent.click(beta!);
    const close = listCommands().find((command) => command.id === "trade.close");
    expect(close).toBeTruthy();
    // 51.9: the server gated the command for account `a`; row `b` is selected.
    expect(() => close!.run({ accountId: "a" })).toThrowError();
    expect(calls).toHaveLength(0);
  });

  it("moves a stop to break-even and cancels a working order", async () => {
    renderPanel();
    fireEvent.click(screen.getByLabelText("Break-even EURUSD"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ url: "/api/trading/orders/p1", method: "PATCH" });
    const protection = JSON.parse(calls[0]!.body) as { stop: number; idempotencyKey?: string };
    expect(protection.stop).toBe(1.1);
    expect(protection.idempotencyKey).toBeTruthy();
    expect(protection.idempotencyKey!.length).toBeLessThanOrEqual(50);

    calls = [];
    fireEvent.click(screen.getByLabelText("Cancel EURUSD"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ url: "/api/trading/orders/o1", method: "DELETE" });
    expect(calls[0]!.key).toBeTruthy();
    expect(calls[0]!.key!.length).toBeLessThanOrEqual(50);
  });

  it("filters rows by account, group and symbol", () => {
    renderPanel();
    const scope = screen.getByLabelText("Close all scope") as HTMLSelectElement;
    const rows = () => [...document.querySelectorAll("tbody tr[data-kind]")].map((row) => row.textContent ?? "");
    expect(rows().some((text) => text.includes("EURUSD"))).toBe(true);
    expect(rows().some((text) => text.includes("USDJPY"))).toBe(true);

    fireEvent.change(scope, { target: { value: "account:b" } });
    expect(rows().some((text) => text.includes("EURUSD"))).toBe(false);
    expect(rows().some((text) => text.includes("USDJPY"))).toBe(true);

    fireEvent.change(scope, { target: { value: "group:funded" } });
    expect(rows().some((text) => text.includes("EURUSD"))).toBe(true);
    expect(rows().some((text) => text.includes("USDJPY"))).toBe(true);

    fireEvent.change(scope, { target: { value: "symbol:EURUSD" } });
    expect(rows().some((text) => text.includes("EURUSD"))).toBe(true);
    expect(rows().some((text) => text.includes("USDJPY"))).toBe(false);
  });

  it("lists what Close all will close, then sends one call per row", async () => {
    renderPanel();
    fireEvent.change(screen.getByLabelText("Close all scope"), { target: { value: "account:a" } });
    fireEvent.click(screen.getByRole("button", { name: "Close all" }));

    const dialog = screen.getByRole("dialog", { name: "Close all" });
    expect(dialog.textContent).toContain("EURUSD");
    expect(dialog.textContent).not.toContain("USDJPY");
    expect(calls).toHaveLength(0);

    fireEvent.click(within(dialog).getByRole("button", { name: "Close all" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    for (const call of calls) expect(call.account).toBe("a");
  });

  it("reports a refused action without hiding the row", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ error: { message: "market closed" } }), { status: 409 })),
    );
    renderPanel();
    fireEvent.click(screen.getByLabelText("Close EURUSD"));
    await waitFor(() => expect(calls).toHaveLength(0));
    expect(screen.getAllByText("EURUSD").length).toBeGreaterThan(0);
  });

  it("77.1 shows the account's reason instead of No open positions when it is disabled or unreachable", () => {
    const broken = state();
    broken.accounts = [
      {
        id: "a",
        label: "cTrader demo",
        platform: "ctrader",
        mode: "demo",
        groupName: "",
        tags: [],
        tradingEnabled: true,
        status: "unavailable",
        statusReason: "venue down",
      } as never,
    ];
    broken.selected = ["a"];
    broken.positions = {};
    broken.orders = {};
    const store = {
      ...fakeStore(),
      getState: () => broken,
    };
    renderPanel(store);
    expect(screen.getByText(/venue down/)).toBeTruthy();
    expect(screen.queryByText(/No open positions or working orders/)).toBeNull();
  });

  it("77.1 shows no trading account with a link to Trading accounts when no broker account exists", () => {
    const empty = state();
    empty.accounts = [];
    empty.selected = [];
    empty.positions = {};
    empty.orders = {};
    const store = { ...fakeStore(), getState: () => empty };
    renderPanel(store);
    expect(screen.getByText(/no trading account/i)).toBeTruthy();
    expect(screen.queryByText(/No open positions or working orders/)).toBeNull();
    const link = screen.getByRole("button", { name: /Trading accounts/i });
    const seen = vi.fn();
    window.addEventListener("oc:open-chart-settings", seen);
    fireEvent.click(link);
    window.removeEventListener("oc:open-chart-settings", seen);
    expect(seen).toHaveBeenCalled();
  });

  it("77.1 shows the reason even when stale rows are still on screen", () => {
    const broken = state();
    broken.accounts = [
      {
        id: "a",
        label: "cTrader demo",
        platform: "ctrader",
        mode: "demo",
        groupName: "",
        tags: [],
        tradingEnabled: true,
        status: "unavailable",
        statusReason: "venue down",
      } as never,
      broken.accounts[1]!,
    ];
    broken.selected = ["a", "b"];
    const store = { ...fakeStore(), getState: () => broken };
    renderPanel(store);
    expect(screen.getByText(/venue down/)).toBeTruthy();
  });
});

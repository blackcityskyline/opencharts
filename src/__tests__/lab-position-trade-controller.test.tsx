import { act, render, waitFor } from "@testing-library/react";
import { useEffect, useState, type Dispatch, type SetStateAction } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import {
  LabPositionTradeController,
} from "@/pages/trading/LabPositionTradeController";
import {
  LAB_POSITION_REFRESH_EVENT,
  activateLabPosition,
} from "@/lib/lab-position-trade";

function position(patch: Partial<DrawingLine> = {}): DrawingLine {
  return {
    id: "pos-1",
    type: "position",
    side: "long",
    color: "#089981",
    price: 1.1,
    stopPrice: 1.095,
    targetPrice: 1.11,
    riskPct: 1,
    ...patch,
  };
}

interface Server {
  orders: Array<{
    id: string;
    symbol: string;
    side: string;
    kind: string;
    lots: number;
    price: number | null;
    stop: number | null;
    take: number | null;
    status: string;
  }>;
  positions: Array<{
    id: string;
    symbol: string;
    side: string;
    lots: number;
    entry: number;
    stop: number | null;
    take: number | null;
  }>;
  trades: Array<Record<string, unknown>>;
  calls: Array<{ method: string; path: string; body?: string; account?: string }>;
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

function install(server: Server) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = new URL(String(input), "http://ocd.test");
      const method = init.method ?? "GET";
      const headers = (init.headers ?? {}) as Record<string, string>;
      const body = typeof init.body === "string" ? init.body : undefined;
      server.calls.push({
        method,
        path: url.pathname,
        body,
        account: headers["x-ocd-account"],
      });
      const json = (payload: unknown, status = 200) =>
        new Response(JSON.stringify(payload), {
          status,
          headers: { "content-type": "application/json" },
        });
      if (url.pathname === "/api/lab/accounts/a1") {
        return json({
          account: {
            id: "a1",
            label: "Lab",
            currency: "USD",
            tags: [],
            status: "active",
          },
          balance: 10_000,
          equity: 10_000,
          initialBalance: 10_000,
          drawdown: 0,
          positions: server.positions,
          orders: server.orders,
          notes: [],
          curve: [],
        });
      }
      if (url.pathname === "/api/trading/orders" && method === "POST") {
        const payload = JSON.parse(body ?? "{}") as {
          symbol: string;
          side: string;
          kind: string;
          lots: number;
          price?: number;
          stop?: number;
          take?: number;
        };
        const id = `o${server.orders.length + 1}`;
        const filled = payload.kind === "market";
        server.orders.push({
          id,
          symbol: payload.symbol,
          side: payload.side,
          kind: payload.kind,
          lots: payload.lots,
          price: payload.price ?? null,
          stop: payload.stop ?? null,
          take: payload.take ?? null,
          status: filled ? "filled" : "working",
        });
        if (filled) {
          server.positions.push({
            id: "p1",
            symbol: payload.symbol,
            side: payload.side === "sell" ? "sell" : "buy",
            lots: payload.lots,
            entry: 1.104,
            stop: payload.stop ?? null,
            take: payload.take ?? null,
          });
        }
        return json({
          order: { order_id: id, status: filled ? "filled" : "working" },
        });
      }
      if (url.pathname.startsWith("/api/trading/orders/") && method === "PATCH") {
        const id = url.pathname.split("/").pop()!;
        const patch = JSON.parse(body ?? "{}") as Record<string, unknown>;
        const order = server.orders.find((row) => row.id === id);
        if (order) {
          if (typeof patch.price === "number" && order.kind !== "market") order.price = patch.price;
          if (typeof patch.stop === "number") order.stop = patch.stop;
          if (typeof patch.take === "number") order.take = patch.take;
        }
        const position = server.positions.find((row) => row.id === id);
        if (position) {
          if (typeof patch.stop === "number") position.stop = patch.stop;
          if (typeof patch.take === "number") position.take = patch.take;
        }
        return json({ ok: true });
      }
      if (url.pathname === "/api/journal/trades") {
        return json({ trades: server.trades, total: server.trades.length, limit: 50, offset: 0 });
      }
      return json({}, 404);
    }),
  );
}

const SYMBOL = {
  id: "EURUSD",
  name: "EURUSD",
  displayName: "EUR/USD",
  category: "FOREX",
  contractSize: 100_000,
  tickSize: 0.0001,
  tickValue: 10,
  marginPercent: 2,
  maxLeverage: 50,
  commission: 0,
  swapLong: 0,
  swapShort: 0,
  tradingHoursStart: null,
  tradingHoursEnd: null,
  isActive: true,
};

function Harness({ initial }: { initial?: Partial<DrawingLine> }) {
  const [drawings, setDrawings] = useState<DrawingLine[]>([position(initial)]);
  return (
    <LabPositionTradeController
      accountId="a1"
      symbol="EURUSD"
      marketPrice={1.105}
      symbolInfo={SYMBOL as never}
      drawings={drawings}
      baseUrl="http://ocd.test"
      onUpdateDrawing={(next) =>
        setDrawings((current) => current.map((one) => (one.id === next.id ? next : one)))
      }
    />
  );
}

describe("the lab position tool controller (78.4)", () => {
  it("arms a pending order on the lab account, modifies it when lines move, and records close R", async () => {
    const server: Server = { orders: [], positions: [], trades: [], calls: [] };
    install(server);
    const probe: {
      drawings: DrawingLine[];
      setDrawings: Dispatch<SetStateAction<DrawingLine[]>>;
    } = {
      drawings: [],
      setDrawings: () => undefined,
    };
    function Probe() {
      const [value, setValue] = useState<DrawingLine[]>([position()]);
      useEffect(() => {
        probe.drawings = value;
        probe.setDrawings = setValue;
      }, [value]);
      return (
        <LabPositionTradeController
          accountId="a1"
          symbol="EURUSD"
          marketPrice={1.105}
          symbolInfo={SYMBOL as never}
          drawings={value}
          baseUrl="http://ocd.test"
          onUpdateDrawing={(next) =>
            setValue((current) => current.map((one) => (one.id === next.id ? next : one)))
          }
        />
      );
    }
    render(<Probe />);

    act(() => activateLabPosition("pos-1", "arm"));
    await waitFor(() => expect(server.orders).toHaveLength(1));
    const posted = server.calls.find((call) => call.method === "POST");
    expect(posted?.path).toBe("/api/trading/orders");
    expect(posted?.account).toBe("a1");
    const body = JSON.parse(posted?.body ?? "{}") as Record<string, unknown>;
    expect(body).toMatchObject({
      symbol: "EURUSD",
      side: "buy",
      kind: "limit",
      price: 1.1,
      stop: 1.095,
      take: 1.11,
    });
    expect(String(body.idempotencyKey).length).toBeLessThanOrEqual(50);

    await waitFor(() => expect(probe.drawings[0]?.tradeState).toBe("armed"));
    expect(probe.drawings[0]?.tradeOrderId).toBe("o1");

    // Move the entry line: the working order is modified.
    act(() =>
      probe.setDrawings((current) =>
        current.map((one) => (one.id === "pos-1" ? { ...one, price: 1.098 } : one)),
      ),
    );
    await waitFor(() => {
      const patch = server.calls.find(
        (call) => call.method === "PATCH" && call.path === "/api/trading/orders/o1",
      );
      expect(patch).toBeTruthy();
      expect(patch?.account).toBe("a1");
      const body = JSON.parse(patch?.body ?? "{}") as Record<string, unknown>;
      expect(body.price).toBe(1.098);
    });

    // Fill: the order is filled and a position exists.
    server.orders[0]!.status = "filled";
    server.positions.push({
      id: "p1",
      symbol: "EURUSD",
      side: "buy",
      lots: 0.2,
      entry: 1.1,
      stop: 1.095,
      take: 1.11,
    });
    act(() => window.dispatchEvent(new Event(LAB_POSITION_REFRESH_EVENT)));
    await waitFor(() => expect(probe.drawings[0]?.tradeState).toBe("filled"));
    expect(probe.drawings[0]?.tradePositionId).toBe("p1");

    // Position closes at TP: the trade's R is shown on the closed tool.
    server.positions = [];
    server.trades = [
      {
        id: "t1",
        accountId: "a1",
        symbol: "EURUSD",
        side: "buy",
        openedAt: 1_700_000_000,
        closedAt: 1_700_000_060,
        status: "closed",
        lotsTotal: 0.2,
        entryAvg: 1.1,
        exitAvg: 1.11,
        initialStop: 1.095,
        initialTake: 1.11,
        rMultiple: 2,
        net: 200,
        source: "paper",
        tags: [],
      },
    ];
    act(() => window.dispatchEvent(new Event(LAB_POSITION_REFRESH_EVENT)));
    await waitFor(() => expect(probe.drawings[0]?.tradeState).toBe("closed"));
    expect(probe.drawings[0]?.tradeResultR).toBe(2);
    expect(probe.drawings[0]?.exitPrice).toBe(1.11);
  });

  it("Fill now sends a market order for the lab account, never a broker", async () => {
    const server: Server = { orders: [], positions: [], trades: [], calls: [] };
    install(server);
    render(<Harness />);
    act(() => activateLabPosition("pos-1", "fillNow"));
    await waitFor(() => expect(server.orders).toHaveLength(1));
    const post = server.calls.find((call) => call.method === "POST");
    expect(post?.account).toBe("a1");
    const body = JSON.parse(post?.body ?? "{}") as Record<string, unknown>;
    expect(body.kind).toBe("market");
    expect(body).not.toHaveProperty("price");
    expect(
      server.calls
        .filter((call) => call.method !== "GET")
        .every((call) => call.account === "a1"),
    ).toBe(true);
  });
});

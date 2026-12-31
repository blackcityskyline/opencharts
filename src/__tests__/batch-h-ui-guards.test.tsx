import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ws = vi.hoisted(() => {
  const handlers = new Map<string, (event: unknown) => void>();
  return {
    handlers,
    wsClient: {
      state: "connected",
      subscribe(channel: string, handler: (event: unknown) => void) {
        handlers.set(channel, handler);
        return () => handlers.delete(channel);
      },
      onStateChange() {
        return () => {};
      },
      setSymbolInterest() {},
      subscribeAccounts() {},
      connect() {},
      disconnect() {},
      reauthenticate() {},
      setAccountInterest() {},
    },
  };
});

vi.mock("@/services/ws", () => ({ wsClient: ws.wsClient }));
vi.mock("@/ocd/interest", () => ({ useSymbolInterest: () => {} }));

import { MarketDataBridge } from "@/components/MarketDataBridge";
import { MobileTradingPanel } from "@/components/MobileTradingPanel";
import { OrderModifyDialog } from "@/components/trading-dialogs/OrderModifyDialog";
import { PositionModifyDialog } from "@/components/trading-dialogs/PositionModifyDialog";
import { TradeJournalPanel } from "@/components/trading-dialogs/TradeJournalPanel";
import { useAuthStore, useTradingStore } from "@/services/store";
import { api } from "@/services/api";
import { safeStorage } from "@/lib/safe-storage";
import * as replay from "@/services/replay";
import { tradingStore } from "@/lib/trading-store";

beforeEach(() => {
  ws.handlers.clear();
  useAuthStore.setState({ user: { id: "u1" } as never });
  useTradingStore.setState({ replayVersion: 0, isReplaying: false });
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    cb(0);
    return 1;
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  useAuthStore.setState({ user: null });
  useTradingStore.setState({ replayVersion: 0, isReplaying: false });
});

function renderBridge() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <MarketDataBridge />
    </QueryClientProvider>,
  );
}

describe("replay websocket ownership", () => {
  it("ignores replay events for another user and when no user is signed in", async () => {
    renderBridge();
    const handler = ws.handlers.get("market-data")!;
    expect(handler).toBeTypeOf("function");

    act(() => {
      handler({ eventType: "ReplayStateChanged", action: "started", userId: "u2" });
    });
    expect(useTradingStore.getState().replayVersion).toBe(0);
    expect(useTradingStore.getState().isReplaying).toBe(false);

    useAuthStore.setState({ user: null });
    act(() => {
      handler({ eventType: "ReplayStateChanged", action: "started", userId: "u1" });
    });
    expect(useTradingStore.getState().replayVersion).toBe(0);

    useAuthStore.setState({ user: { id: "u1" } as never });
    await waitFor(() => expect(ws.handlers.get("market-data")).toBeTruthy());
    act(() => {
      ws.handlers.get("market-data")!({
        eventType: "ReplayStateChanged",
        action: "started",
        userId: "u1",
        speed: 2,
      });
    });
    expect(useTradingStore.getState().replayVersion).toBe(1);
    expect(useTradingStore.getState().isReplaying).toBe(true);
  });

  it("does not revive a saved replay without a matching active account", async () => {
    safeStorage.setItem(
      "oc_replay_session",
      JSON.stringify({
        id: "r1",
        status: "PLAYING",
        speed: 1,
        cursorTimestamp: 1_000,
        sessionDate: "2026-11-03",
        symbol: "EURUSD",
        accountId: "acc-2",
      }),
    );
    replay.__resetReplay();
    useTradingStore.setState({
      activeAccountId: null,
      isReplaying: false,
      replaySessionDate: null,
      replayCursorTimestamp: null,
    });
    renderBridge();
    await act(async () => undefined);
    expect(useTradingStore.getState().isReplaying).toBe(false);
    safeStorage.removeItem("oc_replay_session");
  });
});

describe("mobile order validation", () => {
  it("refuses empty, zero or non-finite values instead of coercing them", () => {
    const onPlaceOrder = vi.fn();
    render(
      <MobileTradingPanel
        symbol="EURUSD"
        bid={1.1}
        ask={1.1002}
        positions={[]}
        onPlaceOrder={onPlaceOrder}
      />,
    );

    const lotInput = screen.getByDisplayValue("0.1") as HTMLInputElement;
    fireEvent.change(lotInput, { target: { value: "0" } });
    fireEvent.click(screen.getByRole("button", { name: /BUY/ }));
    expect(onPlaceOrder).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/quantity|lot/i);

    fireEvent.change(lotInput, { target: { value: "0.25" } });
    fireEvent.click(screen.getByRole("button", { name: "LIMIT" }));
    fireEvent.click(screen.getByRole("button", { name: /BUY/ }));
    expect(onPlaceOrder).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/price/i);

    const priceInput = screen.getByPlaceholderText("1.10000") as HTMLInputElement;
    fireEvent.change(priceInput, { target: { value: "-1" } });
    fireEvent.click(screen.getByRole("button", { name: /BUY/ }));
    expect(onPlaceOrder).not.toHaveBeenCalled();

    fireEvent.change(priceInput, { target: { value: "1.105" } });
    fireEvent.click(screen.getByRole("button", { name: /BUY/ }));
    expect(onPlaceOrder).toHaveBeenCalledWith(
      expect.objectContaining({ side: "BUY", quantity: 0.25, type: "LIMIT", price: 1.105 }),
    );
  });
});

describe("modify dialog validation", () => {
  it("refuses a non-finite or negative take profit / stop loss without calling the API", async () => {
    const modifyOrder = vi.spyOn(api, "modifyOrder").mockResolvedValue(undefined as never);
    const { container, rerender } = render(
      <OrderModifyDialog
        order={{
          id: "o1",
          symbolName: "EURUSD",
          side: "BUY",
          type: "LIMIT",
          quantity: 1,
          price: 1.1,
          takeProfit: null,
          stopLoss: null,
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const inputs = container.querySelectorAll('input[type="number"]');
    fireEvent.change(inputs[2]!, { target: { value: "-1" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    expect(modifyOrder).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/take profit/i);

    fireEvent.change(inputs[2]!, { target: { value: "1.2" } });
    fireEvent.change(inputs[3]!, { target: { value: "0" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    expect(modifyOrder).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/stop loss/i);

    rerender(
      <PositionModifyDialog
        position={{
          id: "p1",
          symbolName: "EURUSD",
          side: "LONG",
          quantity: 1,
          entryPrice: 1.1,
          stopLoss: null,
          takeProfit: null,
          openedAt: "2026-01-01T00:00:00Z",
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const modifyPosition = vi.spyOn(api, "modifyPosition").mockResolvedValue(undefined as never);
    const posInputs = document.querySelectorAll('input[type="number"]');
    fireEvent.change(posInputs[0]!, { target: { value: "-1" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    expect(modifyPosition).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/take profit/i);
  });
});

describe("journal input validation", () => {
  it("does not store non-finite journal numbers", () => {
    const onCreateEntry = vi.fn();
    const { container } = render(
      <TradeJournalPanel
        entries={[]}
        isLoading={false}
        accountId="acc-1"
        onCreateEntry={onCreateEntry}
        onUpdateEntry={vi.fn()}
        onDeleteEntry={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: /New/ }));
    const inputs = container.querySelectorAll('input[type="number"]');
    fireEvent.change(inputs[0]!, { target: { value: "-5" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Entry/ }));
    expect(onCreateEntry).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent(/entry/i);

    fireEvent.change(inputs[0]!, { target: { value: "1.1" } });
    fireEvent.change(inputs[2]!, { target: { value: "-25.5" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Entry/ }));
    expect(onCreateEntry).toHaveBeenCalledWith(
      expect.objectContaining({ entryPrice: 1.1, pnl: -25.5 }),
    );
  });
});


describe("77.1 broker position dialog routes", () => {
  it("sends SL/TP and partial close to the server routes with an idempotency key", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const calls: Array<{ url: string; method: string; body: Record<string, unknown>; account: string | null }> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init: RequestInit = {}) => {
        const url = String(input);
        const headers = new Headers(init.headers);
        calls.push({
          url,
          method: init.method ?? "GET",
          body: typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {},
          account: headers.get("x-ocd-account"),
        });
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    vi.spyOn(tradingStore, "getState").mockReturnValue({
      accounts: [
        {
          id: "ct1",
          label: "cTrader demo",
          platform: "ctrader",
          mode: "demo",
          groupName: "",
          tags: [],
          tradingEnabled: true,
        },
      ],
      selected: ["ct1"],
      positions: {},
      orders: {},
      balances: {},
      managed: {},
      connected: true,
      lastSync: 1,
      error: null,
    });
    const resync = vi.spyOn(tradingStore, "resync").mockResolvedValue(undefined);
    const { container } = render(
      <PositionModifyDialog
        position={{
          id: "p1",
          symbolName: "EURUSD",
          side: "LONG",
          quantity: 1,
          entryPrice: 1.1,
          stopLoss: null,
          takeProfit: null,
          openedAt: "2026-01-01T00:00:00Z",
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const inputs = container.querySelectorAll('input[type="number"]');
    fireEvent.change(inputs[0]!, { target: { value: "1.2" } });
    fireEvent.change(inputs[1]!, { target: { value: "1.05" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ url: "/api/trading/orders/p1", method: "PATCH", account: "ct1" });
    expect(calls[0]!.body).toMatchObject({ take: 1.2, stop: 1.05 });
    expect(String(calls[0]!.body.idempotencyKey).length).toBeLessThanOrEqual(50);
    await waitFor(() => expect(resync).toHaveBeenCalled());

    fireEvent.click(screen.getByRole("button", { name: /Partial Close/i }));
    const partialInput = container.querySelector('input[type="number"]')!;
    fireEvent.change(partialInput, { target: { value: "0.5" } });
    fireEvent.click(screen.getByRole("button", { name: /Close 0\.5/i }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toMatchObject({
      url: "/api/trading/positions/p1/close",
      method: "POST",
      account: "ct1",
    });
    expect(calls[1]!.body.lots).toBe(0.5);
    expect(String(calls[1]!.body.idempotencyKey).length).toBeLessThanOrEqual(50);
  });
});


describe("77.1 review guards", () => {
  it("clears a removed SL/TP with explicit flags and keeps replay off the broker", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const calls: Array<{ url: string; method: string; body: Record<string, unknown>; account: string | null }> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init: RequestInit = {}) => {
        calls.push({
          url: String(input),
          method: init.method ?? "GET",
          body: typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {},
          account: new Headers(init.headers).get("x-ocd-account"),
        });
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    vi.spyOn(tradingStore, "getState").mockReturnValue({
      accounts: [
        {
          id: "ct1",
          label: "cTrader demo",
          platform: "ctrader",
          mode: "demo",
          groupName: "",
          tags: [],
          tradingEnabled: true,
        },
      ],
      selected: ["ct1"],
      positions: {},
      orders: {},
      balances: {},
      managed: {},
      connected: true,
      lastSync: 1,
      error: null,
    });
    vi.spyOn(tradingStore, "resync").mockResolvedValue(undefined);
    const { rerender } = render(
      <PositionModifyDialog
        position={{
          id: "p1",
          symbolName: "EURUSD",
          side: "LONG",
          quantity: 1,
          entryPrice: 1.1,
          stopLoss: 1.05,
          takeProfit: 1.2,
          openedAt: "2026-01-01T00:00:00Z",
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const inputs = document.querySelectorAll('input[type="number"]');
    fireEvent.change(inputs[0]!, { target: { value: "" } });
    fireEvent.change(inputs[1]!, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ method: "PATCH", account: "ct1" });
    expect(calls[0]!.body).toMatchObject({ clearStop: true, clearTake: true });

    // Same dialog in replay must not call the broker.
    calls.length = 0;
    useTradingStore.setState({ isReplaying: true, replayCursorTimestamp: 1_000 });
    rerender(
      <PositionModifyDialog
        key="replay"
        position={{
          id: "p1",
          symbolName: "EURUSD",
          side: "LONG",
          quantity: 1,
          entryPrice: 1.1,
          stopLoss: null,
          takeProfit: null,
          openedAt: "2026-01-01T00:00:00Z",
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const replayInputs = document.querySelectorAll('input[type="number"]');
    fireEvent.change(replayInputs[0]!, { target: { value: "1.2" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    await waitFor(() => expect(calls).toHaveLength(0));
  });

  it("modifies a working order through the server PATCH with an idempotency key", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const calls: Array<{ url: string; method: string; body: Record<string, unknown>; account: string | null }> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init: RequestInit = {}) => {
        calls.push({
          url: String(input),
          method: init.method ?? "GET",
          body: typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {},
          account: new Headers(init.headers).get("x-ocd-account"),
        });
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    vi.spyOn(tradingStore, "getState").mockReturnValue({
      accounts: [
        {
          id: "ct1",
          label: "cTrader demo",
          platform: "ctrader",
          mode: "demo",
          groupName: "",
          tags: [],
          tradingEnabled: true,
        },
      ],
      selected: ["ct1"],
      positions: {},
      orders: {},
      balances: {},
      managed: {},
      connected: true,
      lastSync: 1,
      error: null,
    });
    render(
      <OrderModifyDialog
        order={{
          id: "o1",
          symbolName: "EURUSD",
          side: "BUY",
          type: "LIMIT",
          quantity: 0.2,
          price: 1.09,
          takeProfit: null,
          stopLoss: null,
        }}
        onClose={() => {}}
        onSaved={() => {}}
      />,
    );
    const inputs = document.querySelectorAll('input[type="number"]');
    fireEvent.change(inputs[0]!, { target: { value: "1.095" } });
    fireEvent.click(screen.getByRole("button", { name: /Save Changes/i }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ url: "/api/trading/orders/o1", method: "PATCH", account: "ct1" });
    expect(calls[0]!.body.price).toBe(1.095);
    expect(String(calls[0]!.body.idempotencyKey).length).toBeLessThanOrEqual(50);
  });
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cancelSend, confirmSend, getPendingSend, requestTrade } from "@/lib/trade-actions";
import { resetTradeSession, setTradeConfig } from "@/lib/trade-session";
import { tradingStore } from "@/lib/trading-store";
import { useReplayPaperStore } from "@/pages/trading/replay-paper";
import { api } from "@/services/api";
import { useTradingStore } from "@/services/store";

const SPEC = {
  tickSize: 0.0001,
  tickValue: 10,
  lotStep: 0.01,
  minLot: 0.01,
  maxLot: 100,
};

beforeEach(() => {
  localStorage.clear();
  cancelSend();
  resetTradeSession();
  useReplayPaperStore.getState().reset();
  setTradeConfig({
    lastPrice: 1.2,
    spec: SPEC,
    balance: 10_000,
    equity: 10_000,
    accountCurrency: "USD",
  });
  vi.spyOn(tradingStore, "getState").mockReturnValue({
    accounts: [
      { id: "paper", label: "Paper", platform: "paper", mode: "demo", groupName: "", tags: [], tradingEnabled: true },
    ],
    selected: ["paper"],
    positions: {},
    orders: {},
    balances: { paper: { balance: 10_000, equity: 10_000, marginUsed: 0, freeMargin: 10_000, confirmed: true } },
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
  });
  useTradingStore.setState({
    isReplaying: true,
    activeAccountId: "paper",
    replayCursorTimestamp: 1_793_667_600_000,
  });
});

afterEach(() => {
  cancelSend();
  resetTradeSession();
  setTradeConfig(null);
  useTradingStore.setState({ isReplaying: false, activeAccountId: null, replayCursorTimestamp: null });
  vi.restoreAllMocks();
});

describe("replay order isolation", () => {
  it("never sends a broker order or writes a journal row during replay", async () => {
    const fetchSpy = vi.fn(async () => new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal("fetch", fetchSpy);
    const journal = vi.spyOn(api, "createJournalEntry").mockResolvedValue({ id: "j1" } as never);
    const place = vi.spyOn(api, "placeOrder").mockResolvedValue({ id: "o1" } as never);

    await requestTrade(
      { side: "long", type: "market", stop: 1.19, take: 1.3, lots: 0 },
      "EURUSD",
    );
    await confirmSend();

    expect(place).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(journal).not.toHaveBeenCalled();
    expect(useReplayPaperStore.getState().trades).toHaveLength(1);
    vi.unstubAllGlobals();
  });

  it("keeps the pending chart send and its idempotency key after a failed attempt (73.21c)", async () => {
    useTradingStore.setState({ isReplaying: false });
    const keys: string[] = [];
    let attempts = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_input: string, init: RequestInit = {}) => {
        keys.push(String((JSON.parse(String(init.body)) as { idempotencyKey: string }).idempotencyKey));
        attempts += 1;
        if (attempts === 1) {
          return new Response(JSON.stringify({ error: { message: "try again" } }), { status: 503 });
        }
        return new Response(JSON.stringify({ order: { order_id: "o1" } }), { status: 200 });
      }),
    );
    vi.spyOn(api, "createJournalEntry").mockResolvedValue({ id: "j1" } as never);

    await requestTrade(
      { side: "long", type: "market", stop: 1.19, take: 1.3, lots: 0 },
      "EURUSD",
    );
    await confirmSend();
    expect(getPendingSend()).not.toBeNull();

    await confirmSend();
    expect(keys).toHaveLength(2);
    expect(keys[0]!.length).toBeLessThanOrEqual(50);
    expect(keys[1]).toBe(keys[0]);
    expect(getPendingSend()).toBeNull();
    vi.unstubAllGlobals();
  });
});

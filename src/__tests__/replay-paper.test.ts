import { beforeEach, describe, expect, it } from "vitest";
import {
  REPLAY_STARTING_BALANCE,
  useReplayPaperStore,
} from "../pages/trading/replay-paper.ts";
import type { PlaceOrderInput } from "../services/schemas.ts";

const state = () => useReplayPaperStore.getState();

const input = (over: Partial<PlaceOrderInput> = {}): PlaceOrderInput => ({
  accountId: "11111111-1111-1111-1111-111111111111",
  symbol: "EURUSD",
  side: "BUY",
  type: "MARKET",
  quantity: 1,
  ...over,
});

beforeEach(() => state().reset());

describe("replay paper trading", () => {
  it("fills a market order at the replay cursor price", () => {
    const result = state().place(input(), 1.1, 1_000);
    expect(result.ok).toBe(true);
    const [trade] = state().trades;
    expect(trade).toMatchObject({
      symbolName: "EURUSD",
      side: "LONG",
      quantity: 1,
      entryPrice: 1.1,
      entryTime: 1_000,
      exitPrice: null,
    });
    expect(result.ok && result.order.status).toBe("FILLED");
  });

  it("refuses a resting order, which replay cannot simulate", () => {
    const result = state().place(input({ type: "LIMIT", price: 1 }), 1.1, 1_000);
    expect(result).toMatchObject({ ok: false });
    expect(state().trades).toHaveLength(0);
  });

  it("closes on the stop level and banks the loss", () => {
    state().place(input({ stopLoss: 1.09 }), 1.1, 1_000);
    state().mark("EURUSD", 1.08, 2_000);
    const [trade] = state().trades;
    expect(trade?.exitPrice).toBe(1.09);
    expect(trade?.realizedPnl).toBeCloseTo(-0.01);
    expect(state().equity.at(-1)?.value).toBeCloseTo(REPLAY_STARTING_BALANCE - 0.01);
  });

  it("partial close keeps the rest open and banks the closed slice", () => {
    state().place(input({ quantity: 4 }), 100, 1_000);
    state().mark("EURUSD", 110, 2_000);
    const id = state().trades[0]!.id;
    state().close(id, 1, 3_000);

    const [trade] = state().trades;
    expect(trade?.quantity).toBe(3);
    expect(trade?.exitPrice).toBeNull();
    expect(trade?.realizedPnl).toBeCloseTo(10);
    // 10 banked plus 3 lots still open at +10.
    expect(state().equity.at(-1)?.value).toBeCloseTo(REPLAY_STARTING_BALANCE + 40);
  });

  it("forgets every trade on reset", () => {
    state().place(input(), 1.1, 1_000);
    state().reset();
    expect(state().trades).toHaveLength(0);
    expect(state().equity).toHaveLength(0);
  });
});

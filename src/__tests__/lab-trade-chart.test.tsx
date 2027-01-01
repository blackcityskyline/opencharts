import { describe, expect, it } from "vitest";
import { labTradeDrawing } from "@/pages/trading/lab-trade-chart";

describe("lab trade chart focus (78.3)", () => {
  it("draws the position tool with the ledger levels for a long", () => {
    const drawing = labTradeDrawing({
      id: "t1",
      symbol: "EURUSD",
      side: "long",
      entry: 1.1,
      stop: 1.09,
      take: 1.12,
      exit: 1.115,
      openedAt: 1_700_000_000,
      closedAt: 1_700_000_060,
    });
    expect(drawing).toMatchObject({
      type: "position",
      side: "long",
      price: 1.1,
      stopPrice: 1.09,
      targetPrice: 1.12,
      exitPrice: 1.115,
    });
  });

  it("mirrors a short and omits missing SL or TP", () => {
    const short = labTradeDrawing({
      id: "t2",
      symbol: "EURUSD",
      side: "short",
      entry: 1.1,
      stop: null,
      take: 1.08,
      exit: 1.09,
      openedAt: 1_700_000_000,
      closedAt: 1_700_000_060,
    });
    expect(short.side).toBe("short");
    expect(short.stopPrice).toBeUndefined();
    expect(short.targetPrice).toBe(1.08);
    expect(short.exitPrice).toBe(1.09);
  });
});

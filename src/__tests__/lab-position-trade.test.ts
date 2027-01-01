import { describe, expect, it } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import {
  labPositionOrder,
  sizeLabPositionTool,
} from "@/lib/lab-position-trade";
import { sizePosition } from "@/lib/sizing";

const SPEC = {
  tickSize: 0.0001,
  tickValue: 10,
  lotStep: 0.01,
  minLot: 0.01,
  maxLot: 100,
};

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

describe("the lab position tool order (78.4)", () => {
  it("derives entry and type from the entry against the market in both directions", () => {
    expect(labPositionOrder(position({ price: 1.1, stopPrice: 1.095 }), 1.105, "arm")).toMatchObject({
      side: "long",
      kind: "limit",
      entry: 1.1,
    });
    expect(labPositionOrder(position({ price: 1.1, stopPrice: 1.095 }), 1.09, "arm")).toMatchObject({
      side: "long",
      kind: "stop",
      entry: 1.1,
    });
    expect(
      labPositionOrder(position({ price: 1.1, stopPrice: 1.105, targetPrice: 1.08 }), 1.095, "arm"),
    ).toMatchObject({ side: "short", kind: "limit", entry: 1.1 });
    expect(
      labPositionOrder(position({ price: 1.1, stopPrice: 1.105, targetPrice: 1.08 }), 1.105, "arm"),
    ).toMatchObject({ side: "short", kind: "stop", entry: 1.1 });
  });

  it("Fill now is a market order at the current price", () => {
    const fill = labPositionOrder(
      position({ price: 1.1, stopPrice: 1.095 }),
      1.104,
      "fillNow",
    );
    expect(fill).toMatchObject({ side: "long", kind: "market", entry: 1.104 });
  });

  it("sizes the lot from the risk budget and stop distance, in % and money", () => {
    const percent = sizeLabPositionTool({
      drawing: position(),
      mode: "arm",
      marketPrice: 1.105,
      balance: 10_000,
      equity: 10_000,
      accountCurrency: "USD",
      spec: SPEC,
      risk: { kind: "percent", value: 1, base: "balance" },
    });
    const expected = sizePosition({
      risk: { kind: "percent", value: 1, base: "balance" },
      balance: 10_000,
      equity: 10_000,
      accountCurrency: "USD",
      entry: 1.1,
      stop: 1.095,
      take: 1.11,
      spec: SPEC,
    });
    expect(percent.ok).toBe(true);
    expect(expected.ok).toBe(true);
    if (percent.ok && expected.ok) {
      expect(percent.lots).toBe(expected.lots);
      expect(percent.actualRisk).toBe(expected.actualRisk);
      expect(percent.order).toMatchObject({
        side: "long",
        kind: "limit",
        entry: 1.1,
        stop: 1.095,
        take: 1.11,
        lots: expected.lots,
      });
    }

    const money = sizeLabPositionTool({
      drawing: position(),
      mode: "arm",
      marketPrice: 1.105,
      balance: 10_000,
      equity: 10_000,
      accountCurrency: "USD",
      spec: SPEC,
      risk: { kind: "amount", value: 50, base: "balance" },
    });
    const expectedMoney = sizePosition({
      risk: { kind: "amount", value: 50, base: "balance" },
      balance: 10_000,
      equity: 10_000,
      accountCurrency: "USD",
      entry: 1.1,
      stop: 1.095,
      take: 1.11,
      spec: SPEC,
    });
    expect(money.ok && expectedMoney.ok && money.lots).toBe(
      expectedMoney.ok ? expectedMoney.lots : -1,
    );
  });
});

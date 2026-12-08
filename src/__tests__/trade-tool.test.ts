import { describe, expect, it } from "vitest";
import { DEFAULT_TRADE_PLAN } from "../lib/trade-plan.ts";
import {
  initialTradeToolState,
  reduceTradeTool,
  snapToTick,
  type TradeToolConfig,
  type TradeToolEvent,
  type TradeToolState,
} from "../lib/trade-tool.ts";

/**
 * 35.2 — the magic-entry reducer. No React and no chart: events in, state out,
 * and a `ready` state that carries one order intent and nothing else.
 */

const CONFIG: TradeToolConfig = {
  lastPrice: 1.1,
  spec: { tickSize: 0.0001, tickValue: 10, lotStep: 0.01, minLot: 0.01, maxLot: 100 },
  balance: 10_000,
  equity: 10_000,
  accountCurrency: "USD",
};

const RISK = { kind: "percent" as const, value: 1, base: "balance" as const };

function run(events: TradeToolEvent[], cfg: TradeToolConfig = CONFIG): TradeToolState {
  return events.reduce(
    (state, event) => reduceTradeTool(state, event, cfg),
    initialTradeToolState(RISK),
  );
}

const market = (price: number, extra: TradeToolEvent[] = []): TradeToolEvent[] => [
  { type: "arm", kind: "market" },
  { type: "price", price },
  { type: "click" },
  ...extra,
];

describe("the market flow", () => {
  it("stages a stop then a take and hands back one intent", () => {
    let state = run([{ type: "arm", kind: "market" }]);
    expect(state).toMatchObject({ phase: "armed", kind: "market", level: "stop", entry: null });

    state = reduceTradeTool(state, { type: "price", price: 1.095 }, CONFIG);
    // The preview follows the pointer: 50 ticks x $10 = $500 per lot, $100
    // budget, 0.2 lots.
    expect(state).toMatchObject({ side: "long", preview: { lots: 0.2, stopTicks: 50, riskAmount: 100 } });

    state = reduceTradeTool(state, { type: "click" }, CONFIG);
    expect(state).toMatchObject({ phase: "stop", level: "take", stop: 1.095 });

    state = reduceTradeTool(state, { type: "price", price: 1.11 }, CONFIG);
    expect(state.preview.rr).toBe(2);

    state = reduceTradeTool(state, { type: "click" }, CONFIG);
    expect(state.phase).toBe("ready");
    expect(state.intent).toEqual({
      side: "long",
      type: "market",
      stop: 1.095,
      take: 1.11,
      lots: 0.2,
    });
  });

  it("sides a market order from the stop against the live price", () => {
    const long = run([...market(1.095), { type: "click" }]);
    expect(long.intent).toMatchObject({ side: "long", type: "market" });

    const short = run([...market(1.105), { type: "click" }]);
    expect(short.intent).toMatchObject({ side: "short", type: "market" });
  });

  it("skips the take and still becomes ready", () => {
    const state = run([...market(1.095), { type: "skip" }]);
    expect(state.phase).toBe("ready");
    expect(state.intent).toEqual({ side: "long", type: "market", stop: 1.095, lots: 0.2 });
  });
});

describe("the limit flow", () => {
  it("stages the entry, the stop and the take", () => {
    let state = run([
      { type: "arm", kind: "limit" },
      { type: "price", price: 1.098 },
    ]);
    expect(state).toMatchObject({ phase: "armed", level: "entry" });

    state = reduceTradeTool(state, { type: "click" }, CONFIG);
    expect(state).toMatchObject({ phase: "entry", level: "stop", entry: 1.098 });

    state = reduceTradeTool(state, { type: "price", price: 1.093 }, CONFIG);
    // Entry is below the market and the stop below the entry: a buy limit.
    expect(state).toMatchObject({ side: "long", orderType: "limit", preview: { lots: 0.2 } });
    state = reduceTradeTool(state, { type: "click" }, CONFIG);

    state = reduceTradeTool(state, { type: "price", price: 1.108 }, CONFIG);
    state = reduceTradeTool(state, { type: "click" }, CONFIG);
    expect(state.phase).toBe("ready");
    expect(state.intent).toEqual({
      side: "long",
      type: "limit",
      entry: 1.098,
      stop: 1.093,
      take: 1.108,
      lots: 0.2,
    });
  });

  it("derives a stop order when the entry sits on the other side of the market", () => {
    const state = run([
      { type: "arm", kind: "stop" },
      { type: "price", price: 1.098 },
      { type: "click" },
      { type: "price", price: 1.099 },
      { type: "click" },
      { type: "skip" },
    ]);
    expect(state.phase).toBe("ready");
    expect(state.intent).toMatchObject({ side: "short", type: "stop", entry: 1.098, stop: 1.099 });
  });
});

describe("refusals", () => {
  it("rejects a stop on the far side of a limit entry", () => {
    const state = run([
      { type: "arm", kind: "limit" },
      { type: "price", price: 1.098 },
      { type: "click" },
      { type: "price", price: 1.099 },
      { type: "click" },
    ]);
    expect(state).toMatchObject({ phase: "entry", level: "stop", error: "wrong_side", stop: null });
    expect(state.intent).toBeNull();
  });

  it("refuses a stop exactly at the market price", () => {
    const state = run([...market(1.1)]);
    expect(state).toMatchObject({ phase: "armed", level: "stop", error: "zero_distance" });
    expect(state.stop).toBeNull();
  });

  it("shows the sizer's error instead of an intent when the lot is too small", () => {
    const tiny = { ...CONFIG, balance: 200 };
    const state = run([...market(1.095), { type: "skip" }], tiny);
    expect(state.preview.error).toBe("below_min_lot");
    expect(state.phase).toBe("stop");
    expect(state.intent).toBeNull();
  });
});

describe("Escape", () => {
  const stages: Array<[string, TradeToolEvent[]]> = [
    ["armed", [{ type: "arm", kind: "market" }]],
    ["entry fixed", [{ type: "arm", kind: "limit" }, { type: "price", price: 1.098 }, { type: "click" }]],
    [
      "stop fixed",
      [
        { type: "arm", kind: "limit" },
        { type: "price", price: 1.098 },
        { type: "click" },
        { type: "price", price: 1.093 },
        { type: "click" },
      ],
    ],
    ["ready", [...market(1.095), { type: "click" }]],
  ];

  for (const [name, events] of stages) {
    it(`cancels from ${name}`, () => {
      const state = run([...events, { type: "escape" }]);
      expect(state.phase).toBe("idle");
      expect(state.intent).toBeNull();
      expect(state.preview.lots).toBeNull();
      // The risk budget survives a cancel: it is the trader's setting.
      expect(state.risk).toEqual(RISK);
    });
  }
});

describe("RR and risk", () => {
  it("puts rr(2) exactly 2R from the entry", () => {
    const state = run([...market(1.095), { type: "rr", r: 2 }]);
    expect(state.phase).toBe("ready");
    // 1.1000 + 2 x 0.0050 = 1.1100.
    expect(state.take).toBe(1.11);
    expect(state.intent).toMatchObject({ take: 1.11, stop: 1.095 });
    expect(state.preview.rr).toBe(2);
  });

  it("gives the same size for the same stop distance at a different price", () => {
    const low = run(market(1.095));
    const high = run(market(1.195), { ...CONFIG, lastPrice: 1.2 });
    expect(low.preview).toMatchObject({ lots: 0.2, riskAmount: 100, stopTicks: 50 });
    expect(high.preview).toMatchObject({ lots: 0.2, riskAmount: 100, stopTicks: 50 });
  });

  it("re-sizes when the risk budget changes mid-flight", () => {
    let state = run([{ type: "arm", kind: "market" }, { type: "price", price: 1.095 }]);
    expect(state.preview.lots).toBe(0.2);
    state = reduceTradeTool(state, { type: "setRisk", risk: { kind: "amount", value: 50, base: "balance" } }, CONFIG);
    expect(state.preview).toMatchObject({ lots: 0.1, riskAmount: 50 });
  });

  it("snaps the pointer onto the tick grid", () => {
    expect(snapToTick(1.09534, 0.0001)).toBe(1.0953);
    expect(snapToTick(2650.0149, 0.01)).toBe(2650.01);
    expect(snapToTick(60000.3, 0.5)).toBe(60000.5);
  });
});

describe("a plan removes the take click", () => {
  const PLAN_CONFIG: TradeToolConfig = { ...CONFIG, plan: DEFAULT_TRADE_PLAN };

  it("takes one click for a planned market order", () => {
    let state = run([{ type: "arm", kind: "market" }, { type: "price", price: 1.095 }], PLAN_CONFIG);
    expect(state.phase).toBe("armed");

    state = reduceTradeTool(state, { type: "click" }, PLAN_CONFIG);
    expect(state.phase).toBe("ready");
    // 3R from 1.1000: 1.1000 + 3 x 0.0050 = 1.1150.
    expect(state.intent).toEqual({ side: "long", type: "market", stop: 1.095, take: 1.115, lots: 0.2 });
  });

  it("takes two clicks for a planned limit order", () => {
    let state = run(
      [
        { type: "arm", kind: "limit" },
        { type: "price", price: 1.098 },
        { type: "click" },
      ],
      PLAN_CONFIG,
    );
    expect(state.phase).toBe("entry");

    state = reduceTradeTool(state, { type: "price", price: 1.093 }, PLAN_CONFIG);
    state = reduceTradeTool(state, { type: "click" }, PLAN_CONFIG);
    expect(state.phase).toBe("ready");
    expect(state.intent).toEqual({
      side: "long",
      type: "limit",
      entry: 1.098,
      stop: 1.093,
      take: 1.113,
      lots: 0.2,
    });
  });

  it("mirrors the plan take for a short", () => {
    const state = run(
      [{ type: "arm", kind: "market" }, { type: "price", price: 1.105 }, { type: "click" }],
      PLAN_CONFIG,
    );
    expect(state.intent).toMatchObject({ side: "short", stop: 1.105, take: 1.085 });
  });

  it("still needs two and three clicks without a plan", () => {
    let market = run([{ type: "arm", kind: "market" }, { type: "price", price: 1.095 }, { type: "click" }]);
    expect(market.phase).toBe("stop");
    market = reduceTradeTool(market, { type: "price", price: 1.11 }, CONFIG);
    market = reduceTradeTool(market, { type: "click" }, CONFIG);
    expect(market.phase).toBe("ready");

    let limit = run([
      { type: "arm", kind: "limit" },
      { type: "price", price: 1.098 },
      { type: "click" },
    ]);
    expect(limit.phase).toBe("entry");
    limit = reduceTradeTool(limit, { type: "price", price: 1.093 }, CONFIG);
    limit = reduceTradeTool(limit, { type: "click" }, CONFIG);
    expect(limit.phase).toBe("stop");
    limit = reduceTradeTool(limit, { type: "price", price: 1.108 }, CONFIG);
    limit = reduceTradeTool(limit, { type: "click" }, CONFIG);
    expect(limit.phase).toBe("ready");
  });
});

describe("fixed lots", () => {
  it("previews the real risk of the chosen size", () => {
    let state = run([{ type: "arm", kind: "market" }, { type: "price", price: 1.095 }]);
    state = reduceTradeTool(
      state,
      { type: "setRisk", risk: { kind: "fixedLots", value: 0.5, base: "balance" } },
      CONFIG,
    );
    // 0.5 lots x 50 ticks x $10 = $250, and that is the risk shown.
    expect(state.preview).toMatchObject({
      lots: 0.5,
      riskAmount: 250,
      actualRisk: 250,
    });
  });
});

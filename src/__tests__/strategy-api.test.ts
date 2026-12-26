import { describe, expect, it, vi } from "vitest";
import { runStrategy } from "../sdk/strategy/run.ts";
import type { StrategyRunConfig, StrategyStep, StrategySymbolSpec } from "../sdk/strategy/types.ts";

/**
 * Pins `docs/design/STRATEGY_API.md` (ROADMAP 56.5): the cursor guard, the
 * t+1 queue, order mechanics, limits, sizing, calendar, state and budgets.
 */

const BASE = 1_699_999_800; // a five-minute boundary

const SPEC: StrategySymbolSpec = {
  tickSize: 0.0001,
  tickValue: 10,
  lotStep: 0.01,
  minLot: 0.01,
  maxLot: 100,
  contractSize: 100_000,
  base: "EUR",
  quote: "USD",
  accountCurrency: "USD",
};

function bar(index: number, open: number, high: number, low: number, close: number): StrategyStep {
  return { time: BASE + index * 60, open, high, low, close, volume: 1 };
}

const STEPS: StrategyStep[] = [
  bar(0, 1.1, 1.101, 1.099, 1.1),
  bar(1, 1.1005, 1.102, 1.0995, 1.101),
  bar(2, 1.101, 1.106, 1.099, 1.105),
  bar(3, 1.105, 1.107, 1.104, 1.106),
  bar(4, 1.106, 1.1065, 1.103, 1.104),
  bar(5, 1.104, 1.105, 1.101, 1.102),
  bar(6, 1.102, 1.103, 1.1, 1.101),
  bar(7, 1.101, 1.102, 1.099, 1.1),
  bar(8, 1.1, 1.101, 1.098, 1.099),
  bar(9, 1.099, 1.1, 1.097, 1.098),
];

function config(overrides: Partial<StrategyRunConfig> = {}): StrategyRunConfig {
  return {
    symbol: "EURUSD",
    stepSeconds: 60,
    anchor: "calendar_day",
    steps: STEPS,
    spec: SPEC,
    account: {
      status: "active",
      equity: 10_000,
      balance: 10_000,
      marginUsed: 0,
      positions: [],
      orders: [],
      dayResult: 0,
    },
    seed: 7,
    ...overrides,
  };
}

/** A strategy body wrapped in the one top-level call the loader accepts. */
function strategy(id: string, body: string, extra = ""): string {
  return `strategy({ id: "${id}", name: "${id}", ${extra}${body} });`;
}

const OPEN_ONCE = strategy(
  "test.open-once",
  `init(c) { c.state.opened = false; },
   onStep(c, step) {
     if (!c.state.opened) {
       c.state.opened = true;
       c.state.id = c.order({ side: "long", type: "market", size: 1, tag: "first" });
     }
   },`,
);

describe("strategy api (56.5)", () => {
  it("is deterministic: the same source and inputs give the same trades", () => {
    const first = runStrategy(OPEN_ONCE, config());
    const second = runStrategy(OPEN_ONCE, config());
    expect(first.ok).toBe(true);
    expect(first.fills.length).toBe(1);
    expect(JSON.stringify(second.fills)).toBe(JSON.stringify(first.fills));
    expect(JSON.stringify(second.orders)).toBe(JSON.stringify(first.orders));
  });

  it("lets a different seed change only what c.random feeds", () => {
    const source = strategy(
      "test.seed",
      `onStep(c) { c.log(c.random().toFixed(6) + ":" + c.now); },`,
    );
    const one = runStrategy(source, config({ seed: 1 }));
    const two = runStrategy(source, config({ seed: 2 }));
    expect(two.fills).toEqual(one.fills);
    expect(two.orders).toEqual(one.orders);
    expect(two.logs).not.toEqual(one.logs);
  });

  it("fills a market order at the next step's open, never at the step that made it", () => {
    const report = runStrategy(OPEN_ONCE, config());
    expect(report.fills[0]!.time).toBe(STEPS[1]!.time);
    expect(report.fills[0]!.price).toBeCloseTo(STEPS[1]!.open, 10);
    expect(report.fills[0]!.price).not.toBe(STEPS[0]!.close);
  });

  it("fills a limit order crossed on t+1 at the limit or better", () => {
    const report = runStrategy(
      strategy(
        "test.limit",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "limit", size: 1, price: 1.1005 });
           }
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(1);
    expect(report.fills[0]!.time).toBe(STEPS[1]!.time);
    expect(report.fills[0]!.price).toBeLessThanOrEqual(1.1005);
    expect(report.fills[0]!.price).toBeCloseTo(1.1005, 10);
  });

  it("applies the spread of the execution port to a market fill", () => {
    const report = runStrategy(OPEN_ONCE, config({ costs: { spread: 0.0002 } }));
    expect(report.fills[0]!.price).toBeCloseTo(STEPS[1]!.open + 0.0001, 10);
  });

  it("never sees data after the cursor at any cutoff, including a bar close", () => {
    const source = strategy(
      "test.poison",
      `init(c) { c.state.n = 0; },
       onStep(c) {
         c.state.n += 1;
         if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
         if (c.state.n === 3) c.closeAll();
         if (c.state.n === 4) c.order({ side: "short", type: "market", size: 1 });
       },
       onBarClose(c) { c.log(String(c.bars("M5", 1)[0].close)); },`,
      `timeframes: ["M5"], `,
    );
    const full = runStrategy(source, config());
    const garbage = (step: StrategyStep): StrategyStep => ({
      ...step,
      open: step.open * 1_000,
      high: step.high * 1_000,
      low: step.low * 1_000,
      close: step.close * 1_000,
    });
    const nan = (step: StrategyStep): StrategyStep => ({
      ...step,
      open: Number.NaN,
      high: Number.NaN,
      low: Number.NaN,
      close: Number.NaN,
    });
    for (const cutoffIndex of [1, 5, 9]) {
      for (const poison of [garbage, nan]) {
        const poisoned = STEPS.map((step, index) => (index <= cutoffIndex ? step : poison(step)));
        const after = runStrategy(source, config({ steps: poisoned }));
        const cutoff = STEPS[cutoffIndex]!.time;
        expect(after.fills.filter((fill) => fill.time <= cutoff), `k=${cutoffIndex}`).toEqual(
          full.fills.filter((fill) => fill.time <= cutoff),
        );
      }
    }
  });

  it("throws access_after_cursor when a script asks for the bar after the cursor", () => {
    const report = runStrategy(
      strategy(
        "test.cursor",
        `init(c) { c.state.n = 0; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 6) {
             const bars = c.bars("M5", 1);
             c.log(String(bars[0].close));
             c.log(String(bars[1] && bars[1].close));
           }
         },`,
        `timeframes: ["M5"], `,
      ),
      config(),
    );
    expect(report.ok).toBe(false);
    expect(report.error?.kind).toBe("access_after_cursor");
  });

  it("closes a fraction of a position and keeps the rest", () => {
    const report = runStrategy(
      strategy(
        "test.partial",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
           if (c.state.n === 4) c.close(c.state.pos, { fraction: 0.5 });
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(2);
    expect(report.fills[1]!.lots).toBeCloseTo(0.5, 10);
    expect(report.fills[1]!.time).toBe(STEPS[4]!.time);
    expect(report.fills[1]!.price).toBeCloseTo(1.106, 10);
    expect(report.account.positions.length).toBe(1);
    expect(report.account.positions[0]!.lots).toBeCloseTo(0.5, 10);
    expect(report.account.balance).toBeCloseTo(10_275, 6);
    // The closed slice is on the report for the journal (56.8).
    expect(report.trades.length).toBe(1);
    expect(report.trades[0]).toMatchObject({ symbol: "EURUSD", side: "long", lots: 0.5 });
    expect(report.trades[0]!.entry).toBeCloseTo(report.fills[0]!.price, 10);
    expect(report.trades[0]!.exit).toBeCloseTo(report.fills[1]!.price, 10);
    expect(report.trades[0]!.mfe).toBeCloseTo(0.0065, 10);
    expect(report.trades[0]!.mae).toBeCloseTo(0.0015, 10);
  });

  it("charges commission on both deals and keeps the stop distance for R", () => {
    const report = runStrategy(
      strategy(
        "test.costs",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) {
             c.order({ side: "long", type: "market", size: 1, stop: 1.095 });
           }
           if (c.state.n === 4) c.close(c.state.pos);
         },`,
      ),
      config({ costs: { spread: 0, commissionPerLot: 7 } }),
    );
    // Gross 550, minus commission on the entry deal and the exit deal.
    expect(report.account.balance).toBeCloseTo(10_536, 6);
    expect(report.trades[0]!.risk).toBeCloseTo(1.1005 - 1.095, 10);
  });

  it("refuses a close fraction outside (0, 1]", () => {
    const report = runStrategy(
      strategy(
        "test.fraction",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
           if (c.state.n === 3) c.close(c.state.pos, { fraction: 0 });
           if (c.state.n === 4) c.close(c.state.pos, { fraction: 2 });
         },`,
      ),
      config(),
    );
    expect(report.refusals.invalid_order).toBe(2);
    expect(report.account.positions.length).toBe(1);
  });

  it("moves the stop to break-even plus the offset", () => {
    const report = runStrategy(
      strategy(
        "test.breakeven",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) {
             c.order({ side: "long", type: "market", size: 1, stop: 1.095 });
           }
           if (c.state.n === 3) c.breakEven(c.state.pos, { offsetTicks: 10 });
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    const stop = report.events.find((event) => event.kind === "stopHit");
    if (stop?.kind !== "stopHit") throw new Error("no stop");
    expect(stop.price).toBeCloseTo(1.1015, 10);
    expect(stop.time).toBe(STEPS[5]!.time);
    expect(report.account.balance).toBeCloseTo(10_100, 6);
  });

  it("trails in ticks, from the close and never from the intrabar extreme", () => {
    const report = runStrategy(
      strategy(
        "test.trail-ticks",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
           if (c.state.n === 2) c.trail(c.state.pos, { ticks: 20 });
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    const stop = report.events.find((event) => event.kind === "stopHit");
    if (stop?.kind !== "stopHit") throw new Error("no stop");
    // step 3 closes at 1.106 (its high 1.107 would give 1.105), so best 1.106
    // and a 20-tick (0.002) trail puts the stop at 1.104.
    expect(stop.price).toBeCloseTo(1.104, 10);
    expect(report.account.balance).toBeCloseTo(10_350, 6);
  });

  it("trails by ATR on the closed values", () => {
    const report = runStrategy(
      strategy(
        "test.trail-atr",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
           if (c.state.n === 3) c.trail(c.state.pos, { atr: { period: 2, mult: 1 } });
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    const stop = report.events.find((event) => event.kind === "stopHit");
    if (stop?.kind !== "stopHit") throw new Error("no stop");
    // ATR(2) over steps 0 and 1 is 0.0025; best 1.106 -> stop 1.1035, hit on step 4.
    expect(stop.price).toBeCloseTo(1.1035, 9);
    expect(stop.time).toBe(STEPS[4]!.time);
  });

  it("exits at the requested time at that step's open", () => {
    const report = runStrategy(
      strategy(
        "test.exit-at",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
           if (c.state.n === 2) c.exitAt(c.state.pos, ${STEPS[5]!.time});
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(2);
    expect(report.fills[1]!.time).toBe(STEPS[5]!.time);
    expect(report.fills[1]!.price).toBeCloseTo(STEPS[5]!.open, 10);
    expect(report.account.balance).toBeCloseTo(10_350, 6);
  });

  it("checks the stop before a time exit on the same step (worst case)", () => {
    const report = runStrategy(
      strategy(
        "test.worst-case",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1, stop: 1.101 });
           if (c.state.n === 2) c.exitAt(c.state.pos, ${STEPS[5]!.time});
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.events.some((event) => event.kind === "stopHit")).toBe(true);
    expect(report.account.balance).toBeCloseTo(10_050, 6);
  });

  it("expires a working order after exactly its number of steps", () => {
    const report = runStrategy(
      strategy(
        "test.expiry",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "limit", size: 1, price: 1, expiresSteps: 2 });
           }
         },`,
      ),
      config(),
    );
    expect(report.fills.length).toBe(0);
    expect(report.orders[0]!.status).toBe("cancelled");
    const expired = report.events.find(
      (event) => event.kind === "cancelled" && event.reason === "expired",
    );
    if (expired?.kind !== "cancelled") throw new Error("no expiry");
    expect(expired.time).toBe(STEPS[3]!.time);
  });

  it("arms a stop-limit and fills at the limit or better", () => {
    const report = runStrategy(
      strategy(
        "test.stop-limit",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "stopLimit", size: 1, price: 1.103, limit: 1.102 });
           }
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(1);
    expect(report.fills[0]!.time).toBe(STEPS[2]!.time);
    expect(report.fills[0]!.price).toBeCloseTo(1.101, 10);
  });

  it("cancels the second leg of an OCO", () => {
    const report = runStrategy(
      strategy(
        "test.oco",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.state.a = c.order({ side: "long", type: "limit", size: 1, price: 1.1005 });
             c.state.b = c.order({ side: "long", type: "limit", size: 1, price: 1.1002 });
             c.oco([c.state.a, c.state.b]);
           }
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(1);
    expect(
      report.events.some((event) => event.kind === "cancelled" && event.reason === "oco"),
    ).toBe(true);
  });

  it("moves a working order's trigger with modify", () => {
    const report = runStrategy(
      strategy(
        "test.modify-price",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.state.id = c.order({ side: "long", type: "limit", size: 1, price: 1.05 });
             c.modify(c.state.id, { price: 1.1005 });
           }
         },`,
      ),
      config({ costs: { spread: 0 } }),
    );
    expect(report.fills.length).toBe(1);
    expect(report.fills[0]!.time).toBe(STEPS[1]!.time);
    expect(report.fills[0]!.price).toBeCloseTo(1.1005, 10);
  });

  it("refuses a modify of an unknown id by name", () => {
    const report = runStrategy(
      strategy(
        "test.modify-bad",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.modify("nope", { stop: 1 });
           }
         },`,
      ),
      config(),
    );
    expect(report.refusals).toEqual({ invalid_order: 1 });
    expect(report.events).toEqual([
      {
        kind: "rejected",
        rule: "invalid_order",
        message: "modify: nope is not a position or a working order",
        orderId: "nope",
      },
    ]);
  });

  it("rejects a malformed order instead of leaving it working forever", () => {
    const report = runStrategy(
      strategy(
        "test.bad-order",
        `onStep(c) {
           if (c.state.done) return;
           c.state.done = true;
           c.order({ side: "up", type: "weird", size: 1 });
           c.order({ side: "long", type: "stopLimit", size: 1 });
           c.order({ side: "long", type: "stopLimit", size: 1, price: 1.1, limit: 1.2 });
         },`,
      ),
      config(),
    );
    expect(report.refusals.invalid_order).toBe(3);
    expect(report.orders.every((order) => order.status === "rejected")).toBe(true);
  });

  it("does not round an off-grid size into a tradable one", () => {
    const report = runStrategy(
      strategy(
        "test.off-grid",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "market", size: 1.005 });
           }
         },`,
      ),
      config(),
    );
    expect(report.refusals.symbol_spec).toBe(1);
    expect(report.fills.length).toBe(0);
  });

  it("sizes by risk percent through the shared sizing function", () => {
    const report = runStrategy(
      strategy(
        "test.size",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "market", riskPct: 1, stop: 1.09 });
           }
         },`,
      ),
      config(),
    );
    expect(report.fills.length).toBe(1);
    expect(report.fills[0]!.lots).toBeCloseTo(0.1, 10);
  });

  it("refuses a riskPct size below the lot minimum with symbol_spec", () => {
    const report = runStrategy(
      strategy(
        "test.size-min",
        `onStep(c) {
           if (!c.state.done) {
             c.state.done = true;
             c.order({ side: "long", type: "market", riskPct: 0.0001, stop: 1.09 });
           }
         },`,
      ),
      config(),
    );
    expect(report.refusals.symbol_spec).toBe(1);
    expect(report.fills.length).toBe(0);
  });

  it("rejects every reachable limit by its own name", () => {
    const cases: Array<{ rule: string; source: string; config: Partial<StrategyRunConfig> }> = [
      {
        rule: "invalid_order",
        source: strategy(
          "test.rule-invalid",
          `onStep(c) { if (!c.state.done) { c.state.done = true; c.order({ side: "up", type: "market", size: 1 }); } },`,
        ),
        config: {},
      },
      {
        rule: "symbol_spec",
        source: strategy(
          "test.rule-spec",
          `onStep(c) { if (!c.state.done) { c.state.done = true; c.order({ side: "long", type: "market", size: 0.005 }); } },`,
        ),
        config: {},
      },
      {
        rule: "max_lots_per_order",
        source: OPEN_ONCE,
        config: { limits: { maxLotsPerOrder: 0.5 } },
      },
      {
        rule: "max_open_lots",
        source: OPEN_ONCE,
        config: { limits: { maxOpenLots: 0.5 } },
      },
      {
        rule: "max_daily_loss",
        source: OPEN_ONCE,
        config: {
          limits: { maxDailyLoss: 5_000 },
          account: { ...config().account, dayResult: -6_000 },
        },
      },
      {
        rule: "margin",
        source: OPEN_ONCE,
        config: {
          leverage: 10,
          account: { ...config().account, equity: 1_000, balance: 1_000 },
        },
      },
      {
        rule: "symbol_not_allowed",
        source: OPEN_ONCE,
        config: { limits: { allowedSymbols: ["GBPUSD"] } },
      },
      {
        rule: "account_state",
        source: OPEN_ONCE,
        config: { account: { ...config().account, status: "paused" } },
      },
      {
        rule: "per_step_order_cap",
        source: strategy(
          "test.rule-cap",
          `onStep(c) {
             if (!c.state.done) {
               c.state.done = true;
               for (let i = 0; i < 21; i += 1) c.order({ side: "long", type: "limit", size: 1, price: 1 });
             }
           },`,
        ),
        config: {},
      },
    ];
    for (const testCase of cases) {
      const report = runStrategy(testCase.source, config(testCase.config));
      expect(report.refusals[testCase.rule as keyof typeof report.refusals], testCase.rule).toBe(1);
      expect(
        report.events.some((event) => event.kind === "rejected" && event.rule === testCase.rule),
        testCase.rule,
      ).toBe(true);
    }
  });

  it("keeps calendar actual values hidden until their own time", () => {
    const report = runStrategy(
      strategy(
        "test.calendar",
        `init(c) { c.state.n = 0; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) {
             const event = c.calendar.upcoming(10)[0];
             c.log("before:" + String(event && event.actual));
           }
           if (c.state.n === 4) {
             const event = c.calendar.recent(10)[0];
             c.log("after:" + String(event && event.actual));
           }
         },`,
      ),
      config({
        calendar: [{ time: BASE + 120, currency: "USD", impact: "high", actual: "1.2" }],
      }),
    );
    expect(report.logs).toContain("before:null");
    expect(report.logs).toContain("after:1.2");
  });

  it("serves a second instrument and refuses an unknown one by name", () => {
    const report = runStrategy(
      strategy(
        "test.symbols",
        `onStep(c) {
           if (c.state.n === undefined) {
             c.state.n = 0;
             c.log(String(c.symbols.get("GBPUSD").bars("M5", 1).length));
           }
           c.state.n += 1;
           if (c.state.n === 2) c.symbols.get("NOPE");
         },`,
        `timeframes: ["M5"], `,
      ),
      config({ symbols: { GBPUSD: STEPS.map((step) => ({ ...step, close: 1.27 })) } }),
    );
    expect(report.ok).toBe(false);
    expect(report.error?.message).toContain("symbol_unavailable");
    expect(report.logs[0]).toBe("0");
  });

  it("exposes c.series and one incremental ta instance per call site", () => {
    const report = runStrategy(
      `let sma;\n` + strategy(
        "test.series",
        `onStep(c) {
           c.state.n = (c.state.n || 0) + 1;
           if (c.state.n === 4) c.log(String(sma.at(0)));
           sma = c.ta.sma(c.series("close"), 2);
         },`,
      ),
      config(),
    );
    expect(report.ok).toBe(true);
    // SMA(2) of the closes at steps 2 and 3: (1.105 + 1.106) / 2.
    expect(Number(report.logs[0])).toBeCloseTo(1.1055, 10);
  });

  it("resumes a snapshot with an open position and a working order", () => {
    const source = strategy(
      "test.resume",
      `init(c) { if (c.state.n === undefined) c.state.n = 0; },
       onStep(c) {
         c.state.n += 1;
         if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
         if (c.state.n === 4) c.order({ side: "long", type: "limit", size: 1, price: 1.05 });
         if (c.state.n === 7) c.closeAll();
       },`,
    );
    const full = runStrategy(source, config());
    const first = runStrategy(source, config({ steps: STEPS.slice(0, 5) }));
    expect(first.account.positions.length).toBe(1);
    expect(first.account.orders.length).toBe(1);
    const second = runStrategy(
      source,
      config({
        steps: STEPS.slice(5),
        state: first.state,
        execution: first.execution,
      }),
    );
    expect(JSON.stringify([...first.fills, ...second.fills])).toBe(JSON.stringify(full.fills));
    expect(second.state.n).toBe(full.state.n);
  });

  it("reads a host-computed indicator column at the cursor and refuses an unknown name", () => {
    const source = strategy(
      "test.indicator",
      `onStep(c) {
         c.state.n = (c.state.n || 0) + 1;
         if (c.state.n === 1) c.log(String(c.indicator("SMA")));
         if (c.state.n === 3) c.log(String(c.indicator("SMA")));
         if (c.state.n === 4) c.indicator("NOPE");
       },`,
    );
    const columns = [Number.NaN, Number.NaN, 1.5, 1.6];
    const report = runStrategy(source, config({ indicators: { SMA: columns } }));
    expect(report.logs[0]).toBe("NaN");
    expect(report.logs[1]).toBe("1.5");
    expect(report.ok).toBe(false);
    expect(report.error?.message).toContain("indicator_not_accelerated");
  });

  it("refuses a state over the 64 KB cap", () => {
    const report = runStrategy(
      strategy("test.big-state", `onStep(c) { c.state.big = "x".repeat(70_000); },`),
      config(),
    );
    expect(report.ok).toBe(false);
    expect(report.error?.kind).toBe("budget");
  });

  it("stops a runaway step through any context call and keeps the host alive", () => {
    const report = runStrategy(
      strategy("test.budget-forming", `onStep(c) { while (true) c.forming("step"); },`),
      config({ stepBudgetMs: 1 }),
    );
    expect(report.ok).toBe(false);
    expect(report.error?.kind).toBe("budget");
    expect(runStrategy(OPEN_ONCE, config()).ok).toBe(true);
  });

  it("fills a gapped-through stop at the open, not at the unreachable stop", () => {
    const gapped: StrategyStep[] = [
      bar(0, 1.1, 1.101, 1.099, 1.1),
      bar(1, 1.1005, 1.102, 1.0995, 1.101),
      bar(2, 1.09, 1.091, 1.089, 1.09),
    ];
    const long = runStrategy(
      strategy(
        "test.gap-stop-long",
        `init(c) { c.state.n = 0; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1, stop: 1.095 });
         },`,
      ),
      config({ steps: gapped, costs: { spread: 0 } }),
    );
    const stop = long.events.find((event) => event.kind === "stopHit");
    if (stop?.kind !== "stopHit") throw new Error("no stop");
    expect(stop.price).toBeCloseTo(1.09, 10);

    const shortGapped: StrategyStep[] = [
      bar(0, 1.1, 1.101, 1.099, 1.1),
      bar(1, 1.1005, 1.102, 1.0995, 1.101),
      bar(2, 1.112, 1.113, 1.111, 1.112),
    ];
    const short = runStrategy(
      strategy(
        "test.gap-stop-short",
        `init(c) { c.state.n = 0; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) c.order({ side: "short", type: "market", size: 1, stop: 1.106 });
         },`,
      ),
      config({ steps: shortGapped, costs: { spread: 0 } }),
    );
    const shortStop = short.events.find((event) => event.kind === "stopHit");
    if (shortStop?.kind !== "stopHit") throw new Error("no stop");
    expect(shortStop.price).toBeCloseTo(1.112, 10);
  });

  it("refuses non-finite prices, stops and takes instead of failing open", () => {
    const report = runStrategy(
      strategy(
        "test.nan-fields",
        `init(c) { c.state.n = 0; },
         onOrderEvent(c, e) { if (e.kind === "filled" && e.positionId) c.state.pos = e.positionId; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === 1) {
             c.order({ side: "long", type: "market", size: 1, stop: Number.NaN });
             c.order({ side: "long", type: "market", size: 1, take: Number.POSITIVE_INFINITY });
             c.order({ side: "long", type: "market", size: 1, price: Number.NaN });
             c.order({ side: "long", type: "market", size: 1, stop: 1.095 });
           }
           if (c.state.n === 3 && c.state.pos) {
             c.modify(c.state.pos, { stop: Number.NaN });
             c.modify(c.state.pos, { take: Number.POSITIVE_INFINITY });
           }
         },`,
      ),
      config({ leverage: 20, costs: { spread: 0 } }),
    );
    expect(report.refusals.invalid_order).toBe(5);
    expect(report.fills).toHaveLength(1);
    expect(report.fills[0]!.price).toBeCloseTo(STEPS[1]!.open, 10);
    expect(report.account.positions[0]!.stop).toBeCloseTo(1.095, 10);
  });

  it("does not let a script mutate the symbol spec used by validation and P&L", () => {
    const body = (mutate: boolean): string => strategy(
      mutate ? "test.spec-frozen" : "test.spec-clean",
      `init(c) { ${mutate ? "try { c.spec.contractSize = 1; } catch (error) {}" : ""} },
       onStep(c) {
         c.state.n = (c.state.n || 0) + 1;
         if (c.state.n === 1) {
           c.log("spec:" + c.spec.contractSize);
           c.order({ side: "long", type: "market", size: 1 });
         }
         if (c.state.n === 4) c.closeAll();
       },`,
    );
    const baseline = runStrategy(body(false), config({ spec: { ...SPEC }, costs: { spread: 0 } }));
    const mutated = runStrategy(body(true), config({ spec: { ...SPEC }, costs: { spread: 0 } }));
    expect(mutated.logs).toContain("spec:100000");
    expect(mutated.account.balance).toBeCloseTo(baseline.account.balance, 6);
    expect(mutated.fills).toEqual(baseline.fills);
  });

  it("hides the backing array of c.series from scripts", () => {
    const report = runStrategy(
      strategy(
        "test.series-readonly",
        `onStep(c) {
           c.state.n = (c.state.n || 0) + 1;
           try { c.series("close").values.push(999); } catch (error) {}
           try { c.series("close").push(999); } catch (error) {}
           try { c.series("close").truncate(0); } catch (error) {}
           c.log("p:" + c.price);
         },`,
      ),
      config(),
    );
    expect(report.ok).toBe(true);
    expect(report.logs.slice(0, 2)).toEqual(["p:1.1", "p:1.101"]);
  });

  it("guards plot, log and mark loops with the step budget", () => {
    const loops = [
      'c.plot("x", Number.NaN)',
      'c.log("x")',
      'c.mark({ shape: "circle", position: "aboveBar" })',
    ];
    let now = 0;
    const spy = vi.spyOn(performance, "now").mockImplementation(() => {
      const value = now;
      now += 10;
      return value;
    });
    try {
      for (const call of loops) {
        now = 0;
        const report = runStrategy(
          strategy(`test.guard-${call.length}`, `onStep(c) { for (let i = 0; i < 100; i += 1) ${call}; },`),
          config({ stepBudgetMs: 50 }),
        );
        expect(report.ok, call).toBe(false);
        expect(report.error, call).toEqual({ kind: "budget", message: "step budget exceeded" });
        expect(report.cursor, call).toBe(STEPS[0]!.time);
      }
    } finally {
      spy.mockRestore();
    }
  });

  it("shows the current step's data inside onOrderEvent", () => {
    const report = runStrategy(
      strategy(
        "test.order-event-data",
        `onStep(c) {
           c.state.n = (c.state.n || 0) + 1;
           if (c.state.n === 1) c.order({ side: "long", type: "market", size: 1 });
         },
         onOrderEvent(c, e) {
           if (e.kind === "filled") c.log(c.price + ":" + c.indicator("SMA") + ":" + c.now);
         },`,
      ),
      config({ indicators: { SMA: [10, 20, 30] } }),
    );
    expect(report.logs).toContain(`1.101:20:${STEPS[1]!.time}`);
  });

  it("reports an unknown declared timeframe instead of throwing", () => {
    const report = runStrategy(
      strategy("test.bad-timeframe", `onStep(c) {}`, `timeframes: ["H9"], `),
      config(),
    );
    expect(report.ok).toBe(false);
    expect(report.error?.kind).toBe("compile");
    expect(report.error?.message).toMatch(/unknown timeframe H9/i);
  });

  it("cancels an intent queued on the last step instead of leaving it working", () => {
    const report = runStrategy(
      strategy(
        "test.end-of-run",
        `init(c) { c.state.n = 0; },
         onStep(c) {
           c.state.n += 1;
           if (c.state.n === ${STEPS.length}) c.order({ side: "long", type: "market", size: 1 });
         },`,
      ),
      config(),
    );
    expect(report.fills.length).toBe(0);
    expect(report.orders[0]!.status).toBe("cancelled");
    expect(
      report.events.some((event) => event.kind === "cancelled" && event.reason === "end_of_run"),
    ).toBe(true);
  });

  it("takes the run anchor from the symbol spec when omitted and lets a run override it", () => {
    const source = strategy(
      "test.anchor",
      `onStep(c) { if (!c.state.done) { c.state.done = true; c.log(String(c.forming("1d")?.time)); } },`,
      `timeframes: ["1d"], `,
    );
    const step: StrategyStep = {
      time: 1_793_667_600,
      open: 1.1,
      high: 1.101,
      low: 1.099,
      close: 1.1,
      volume: 1,
    };
    const base = config({ steps: [step] });
    delete (base as Partial<StrategyRunConfig>).anchor;
    const withSpec = (rolloverAnchor: "calendar_day" | "futures_day") => ({
      ...base,
      stepBudgetMs: 1_000,
      spec: { ...SPEC, rolloverAnchor },
    }) as StrategyRunConfig;
    // 17:00 New York (Tuesday) open = 2026-11-02 22:00 UTC.
    expect(runStrategy(source, withSpec("calendar_day")).logs).toEqual(["1793656800"]);
    // 18:00 New York open = 2026-11-02 23:00 UTC.
    expect(runStrategy(source, withSpec("futures_day")).logs).toEqual(["1793660400"]);
    expect(runStrategy(source, { ...withSpec("calendar_day"), anchor: "utc_day" }).logs).toEqual([
      "1793664000",
    ]);
  });
});

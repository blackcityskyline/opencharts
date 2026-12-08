import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/tradeplan/cases.json";
import { DEFAULT_TRADE_PLAN, planLevels, type PlanLevels, type TradePlan } from "../lib/trade-plan.ts";

/**
 * Pins the TS plan ladder to `server/fixtures/tradeplan/cases.json`, which
 * `server/crates/oc-core/src/tradeplan.rs` reads too. Every case carries the
 * arithmetic in `note`.
 */

interface Case {
  name: string;
  note: string;
  plan?: TradePlan;
  input: {
    side: "long" | "short";
    entry: number;
    stop: number;
    lots: number;
    spec: { tickSize: number; tickValue: number; lotStep: number; minLot: number; maxLot: number };
  };
  expect: {
    partials: Array<{ r: number; price: number; lots: number; merged: boolean }>;
    take: { r: number; price: number; lots: number };
    be: { triggerPrice: number; stopPrice: number };
  };
}

const cases = (fixture as { cases: Case[] }).cases;

function close(actual: number, wanted: number): boolean {
  return Math.abs(actual - wanted) < 1e-9;
}

function sum(levels: PlanLevels): number {
  return levels.partials.reduce((total, part) => total + part.lots, 0) + levels.take.lots;
}

describe("trade plan levels", () => {
  it("keeps the arithmetic note on every case", () => {
    for (const entry of cases) {
      expect(entry.note.length, entry.name).toBeGreaterThan(20);
      expect(entry.note, entry.name).toMatch(/=/);
    }
  });

  for (const entry of cases) {
    it(entry.name, () => {
      const levels = planLevels(entry.plan ?? DEFAULT_TRADE_PLAN, entry.input);

      expect(levels.partials).toHaveLength(entry.expect.partials.length);
      entry.expect.partials.forEach((wanted, index) => {
        const part = levels.partials[index]!;
        expect(part.r).toBe(wanted.r);
        expect(close(part.price, wanted.price), `${entry.name}: PT${index + 1} price`).toBe(true);
        expect(close(part.lots, wanted.lots), `${entry.name}: PT${index + 1} lots`).toBe(true);
        expect(part.merged).toBe(wanted.merged);
      });
      expect(levels.take.r).toBe(entry.expect.take.r);
      expect(close(levels.take.price, entry.expect.take.price), `${entry.name}: take price`).toBe(true);
      expect(close(levels.take.lots, entry.expect.take.lots), `${entry.name}: take lots`).toBe(true);
      expect(close(levels.be.triggerPrice, entry.expect.be.triggerPrice), `${entry.name}: BE trigger`).toBe(true);
      expect(close(levels.be.stopPrice, entry.expect.be.stopPrice), `${entry.name}: BE stop`).toBe(true);

      // Every lot is placed somewhere, and no part is off the lot grid.
      expect(sum(levels)).toBeCloseTo(entry.input.lots, 9);
      for (const part of [...levels.partials, levels.take]) {
        expect(part.lots / entry.input.spec.lotStep).toBeCloseTo(
          Math.round(part.lots / entry.input.spec.lotStep),
          6,
        );
      }
    });
  }

  it("mirrors a long and a short around the entry", () => {
    const long = planLevels(DEFAULT_TRADE_PLAN, {
      side: "long",
      entry: 100,
      stop: 99,
      lots: 1,
      spec: { tickSize: 0.01, tickValue: 1, lotStep: 0.01, minLot: 0.01, maxLot: 100 },
    });
    const short = planLevels(DEFAULT_TRADE_PLAN, {
      side: "short",
      entry: 100,
      stop: 101,
      lots: 1,
      spec: { tickSize: 0.01, tickValue: 1, lotStep: 0.01, minLot: 0.01, maxLot: 100 },
    });
    expect(long.take.price).toBe(103);
    expect(short.take.price).toBe(97);
    expect(long.partials.map((p) => p.price)).toEqual([101, 102]);
    expect(short.partials.map((p) => p.price)).toEqual([99, 98]);
  });

  it("has the documented defaults", () => {
    expect(DEFAULT_TRADE_PLAN.take.r).toBe(3);
    expect(DEFAULT_TRADE_PLAN.partials).toEqual([
      { r: 1, share: 1 / 3 },
      { r: 2, share: 1 / 3 },
    ]);
    expect(DEFAULT_TRADE_PLAN.be).toEqual({ triggerR: 0.8, moveToR: 0 });
  });
});

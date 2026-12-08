import { describe, expect, it } from "vitest";
import fixture from "../../server/fixtures/sizing/cases.json";
import { sizePosition, type SizingInput } from "../lib/sizing.ts";

/**
 * Pins the TS sizer to `server/fixtures/sizing/cases.json`, the same file
 * `server/crates/oc-core/src/sizing.rs` reads. Every case states its arithmetic
 * in `note`, so a changed number is a changed note.
 */

interface Case {
  name: string;
  note: string;
  input: SizingInput;
  expect: Partial<{
    lots: number;
    riskAmount: number;
    stopTicks: number;
    riskPerLot: number;
    actualRisk: number;
    rr: number;
    error: string;
  }>;
}

const cases = (fixture as { cases: Case[] }).cases;

function close(actual: number, wanted: number): boolean {
  return Math.abs(actual - wanted) < 1e-6;
}

describe("position sizing", () => {
  it("keeps a hand-checked note on every case", () => {
    for (const entry of cases) {
      expect(entry.note.length, entry.name).toBeGreaterThan(20);
      expect(entry.note, entry.name).toMatch(/=/);
    }
  });

  for (const entry of cases) {
    it(entry.name, () => {
      const result = sizePosition(entry.input);
      if (entry.expect.error) {
        expect(result, entry.note).toEqual({ ok: false, error: entry.expect.error });
        return;
      }
      expect(result.ok, entry.note).toBe(true);
      if (!result.ok) return;
      for (const key of ["lots", "riskAmount", "stopTicks", "riskPerLot", "actualRisk"] as const) {
        const wanted = entry.expect[key];
        if (wanted == null) continue;
        expect(close(result[key], wanted), `${entry.name}: ${key}`).toBe(true);
      }
      if (entry.expect.rr != null) expect(close(result.rr ?? NaN, entry.expect.rr)).toBe(true);
      // The promise of flooring: the real risk never exceeds the budget.
      expect(result.actualRisk).toBeLessThanOrEqual(result.riskAmount + 1e-9);
      // And the size is always a whole number of lot steps.
      const steps = result.lots / entry.input.spec.lotStep;
      expect(Math.abs(steps - Math.round(steps))).toBeLessThan(1e-6);
    });
  }

  it("is symmetric between a long and a short with the same distance", () => {
    const spec = { tickSize: 0.0001, tickValue: 10, lotStep: 0.01, minLot: 0.01, maxLot: 100 };
    const risk = { kind: "percent" as const, value: 1, base: "balance" as const };
    const long = sizePosition({ risk, balance: 10000, equity: 10000, accountCurrency: "USD", entry: 1.1, stop: 1.095, spec });
    const short = sizePosition({ risk, balance: 10000, equity: 10000, accountCurrency: "USD", entry: 1.1, stop: 1.105, spec });
    expect(long).toMatchObject({ ok: true, lots: 0.2 });
    expect(short).toMatchObject({ ok: true, lots: 0.2 });
  });

  it("reports a negative R for a take on the wrong side", () => {
    const result = sizePosition({
      risk: { kind: "amount", value: 100, base: "balance" },
      balance: 10000,
      equity: 10000,
      accountCurrency: "USD",
      entry: 1.1,
      stop: 1.095,
      take: 1.09,
      spec: { tickSize: 0.0001, tickValue: 10, lotStep: 0.01, minLot: 0.01, maxLot: 100 },
    });
    expect(result).toMatchObject({ ok: true, rr: -2 });
  });
});

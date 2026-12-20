import { describe, expect, it } from "vitest";

import { priceDeltaSummary } from "@/lib/chart-plugins/delta-tooltip/delta-tooltip.ts";

describe("delta tooltip summary", () => {
  it("does not divide by a zero first price", () => {
    const summary = priceDeltaSummary(0, 5);
    expect(summary.topLine).toBe("+5.00");
    expect(summary.bottomLine).not.toMatch(/Infinity|NaN/);
    expect(summary.bottomLine).toBe("n/a");
    expect(summary.positive).toBe(true);
  });

  it("keeps the ordinary percentage change", () => {
    expect(priceDeltaSummary(100, 105)).toEqual({
      topLine: "+5.00",
      bottomLine: "+5.00%",
      positive: true,
    });
    expect(priceDeltaSummary(100, 95).bottomLine).toBe("-5.00%");
  });
});

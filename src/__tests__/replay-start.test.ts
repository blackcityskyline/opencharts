import { describe, expect, it } from "vitest";
import type { Time } from "lightweight-charts";
import {
  barCenterX,
  barTimeToSec,
  randomBarTime,
  replaySteps,
  replayDateForBar,
} from "../pages/trading/replay-start.ts";

describe("replay bar start", () => {
  it("reads a unix-timestamp bar unchanged", () => {
    expect(barTimeToSec(1_700_000_000 as Time)).toBe(1_700_000_000);
  });

  it("reads a business day as UTC midnight seconds", () => {
    expect(barTimeToSec({ year: 2024, month: 3, day: 5 } as Time)).toBe(
      Date.UTC(2024, 2, 5) / 1000,
    );
  });

  it("rejects a time it cannot place", () => {
    expect(barTimeToSec("not-a-date" as Time)).toBeNull();
  });

  it("never falls into the first 50 bars of context", () => {
    const bars = Array.from({ length: 100 }, (_, index) => ({ time: index }));
    expect(randomBarTime(bars, () => 0)).toBe(50);
    expect(randomBarTime(bars, () => 0.5)).toBe(75);
    expect(randomBarTime(bars, () => 1)).toBe(99);
    expect(randomBarTime(bars.slice(0, 50), () => 0)).toBeNull();
    expect(randomBarTime([], () => 0)).toBeNull();
  });

  it("centres the start line on the bar it snapped to", () => {
    expect(barCenterX(100, 8)).toBe(104);
    expect(barCenterX(null, 8)).toBeNull();
    expect(barCenterX(Number.NaN, 8)).toBeNull();
  });

  it("names the session date of a bar", () => {
    expect(replayDateForBar(1_700_000_000)).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });

  it("pays out whole steps only, never a fraction of one", () => {
    // One second per step: 1 999 ms has bought exactly one step, and the
    // remainder is carried, so a pace change cannot jump the cursor.
    expect(replaySteps(1_000, 1)).toBe(1);
    expect(replaySteps(1_999, 1)).toBe(1);
    expect(replaySteps(2_000, 1)).toBe(2);
    // 0.5x is two seconds per step; 100x is ten milliseconds per step.
    expect(replaySteps(1_999, 2)).toBe(0);
    expect(replaySteps(4_000, 2)).toBe(2);
    expect(replaySteps(100, 0.01)).toBe(10);
    expect(replaySteps(100, 0)).toBe(0);
    expect(replaySteps(-5, 1)).toBe(0);
  });
});

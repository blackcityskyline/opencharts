import { describe, expect, it } from "vitest";
import type { Time } from "lightweight-charts";
import { barTimeToSec, randomBarTime, replayDateForBar } from "../pages/trading/replay-start.ts";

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

  it("picks a loaded bar uniformly and clamps the edge", () => {
    const bars = [{ time: 10 }, { time: 20 }, { time: 30 }];
    expect(randomBarTime(bars, () => 0)).toBe(10);
    expect(randomBarTime(bars, () => 0.5)).toBe(20);
    expect(randomBarTime(bars, () => 1)).toBe(30);
    expect(randomBarTime([], () => 0)).toBeNull();
  });

  it("names the session date of a bar", () => {
    expect(replayDateForBar(1_700_000_000)).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });
});

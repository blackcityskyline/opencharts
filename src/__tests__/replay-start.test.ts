import { describe, expect, it } from "vitest";
import type { Time } from "lightweight-charts";
import {
  barCenterX,
  barTimeToSec,
  randomBarTime,
  replayAdvanceMs,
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

  it("picks a loaded bar uniformly and clamps the edge", () => {
    const bars = [{ time: 10 }, { time: 20 }, { time: 30 }];
    expect(randomBarTime(bars, () => 0)).toBe(10);
    expect(randomBarTime(bars, () => 0.5)).toBe(20);
    expect(randomBarTime(bars, () => 1)).toBe(30);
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

  it("advances one bar per seconds-per-bar of real time", () => {
    const minute = 60_000;
    // One 1m bar per real second is 60x real time.
    expect(replayAdvanceMs(100, minute, 1)).toBe(6_000);
    expect(replayAdvanceMs(100, minute, 5)).toBe(1_200);
    expect(replayAdvanceMs(100, 5 * minute, 0.5)).toBe(60_000);
    expect(replayAdvanceMs(100, minute, 0)).toBe(0);
  });
});

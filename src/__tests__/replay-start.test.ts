import { describe, expect, it } from "vitest";
import type { Time } from "lightweight-charts";
import {
  barCenterX,
  barTimeToSec,
  dateBoundsForRange,
  DEFAULT_RANDOM_DAY_SETTINGS,
  pickRandomDay,
  replaySteps,
  replayDateForBar,
  seededRandom,
  sessionOpenMs,
  shiftTradingDate,
} from "../pages/trading/replay-start.ts";
import { zonedWallTimeToUtcMs } from "../lib/sessions.ts";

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

  it("opens London at 08:00 Europe/London in winter and summer", () => {
    expect(sessionOpenMs("2026-01-15", "london")).toBe(Date.UTC(2026, 0, 15, 8, 0));
    expect(sessionOpenMs("2026-07-15", "london")).toBe(Date.UTC(2026, 6, 15, 7, 0));
    // Frankfurt is 08:00 Europe/Berlin: 07:00 UTC winter, 06:00 UTC summer.
    expect(sessionOpenMs("2026-01-15", "frankfurt")).toBe(Date.UTC(2026, 0, 15, 7, 0));
    expect(sessionOpenMs("2026-07-15", "frankfurt")).toBe(Date.UTC(2026, 6, 15, 6, 0));
    // NYSE opens 09:30 New York time.
    expect(sessionOpenMs("2026-01-15", "nyse")).toBe(Date.UTC(2026, 0, 15, 14, 30));
    expect(sessionOpenMs("2026-07-15", "nyse")).toBe(Date.UTC(2026, 6, 15, 13, 30));
    expect(zonedWallTimeToUtcMs("Europe/London", "2026-07-15", 8, 0)).toBe(
      Date.UTC(2026, 6, 15, 7, 0),
    );
  });

  it("picks a weekday in the range with the session open and is seedable", () => {
    const bounds = { from: "2026-01-01", to: "2026-01-31" };
    const plan = pickRandomDay(
      { ...DEFAULT_RANDOM_DAY_SETTINGS, start: "london", weekdaysOnly: true },
      bounds,
      seededRandom(7),
    );
    expect(plan).not.toBeNull();
    const day = new Date(`${plan!.date}T00:00:00Z`).getUTCDay();
    expect(day).not.toBe(0);
    expect(day).not.toBe(6);
    expect(plan!.timestampMs).toBe(sessionOpenMs(plan!.date, "london"));
    const again = pickRandomDay(
      { ...DEFAULT_RANDOM_DAY_SETTINGS, start: "london", weekdaysOnly: true },
      bounds,
      seededRandom(7),
    );
    expect(again).toEqual(plan);
    // A weekend-only range yields nothing when weekdays are required.
    expect(
      pickRandomDay(
        { ...DEFAULT_RANDOM_DAY_SETTINGS, weekdaysOnly: true },
        { from: "2026-01-03", to: "2026-01-04" },
        () => 0,
      ),
    ).toBeNull();
  });

  it("skips weekends for session jump and builds 3 month/year/loaded bounds", () => {
    expect(shiftTradingDate("2026-01-02", 1)).toBe("2026-01-05");
    expect(shiftTradingDate("2026-01-05", -1)).toBe("2026-01-02");
    expect(dateBoundsForRange("3m", "2026-04-01")).toEqual({
      from: "2026-01-01",
      to: "2026-04-01",
    });
    expect(dateBoundsForRange("1y", "2026-04-01").from).toBe("2025-04-01");
    expect(dateBoundsForRange("loaded", "2026-04-01", "2025-06-01")).toEqual({
      from: "2025-06-01",
      to: "2026-04-01",
    });
  });
});

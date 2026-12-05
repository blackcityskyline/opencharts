import { describe, expect, it } from "vitest";
import {
  formatTimeAxisMark,
  selectTimeAxisMarks,
} from "../lib/chart-plugins/time-axis-marks/marks.ts";

const AT_10 = Date.UTC(2026, 11, 5, 10, 0) / 1000;
const AT_11 = Date.UTC(2026, 11, 5, 11, 0) / 1000;

describe("time-axis label selection", () => {
  it("marks every step from a whole multiple of the step", () => {
    const marks = selectTimeAxisMarks(AT_10, AT_11, 600, 10);
    expect(marks.map((m) => m.label)).toEqual([
      "10:00",
      "10:10",
      "10:20",
      "10:30",
      "10:40",
      "10:50",
      "11:00",
    ]);
  });

  it("starts at the next multiple when the view starts off-grid", () => {
    const marks = selectTimeAxisMarks(AT_10 + 7 * 60, AT_11, 600, 15);
    expect(marks[0]?.label).toBe("10:15");
    expect(marks.every((m) => m.time % (15 * 60) === 0)).toBe(true);
  });

  it("keeps marks inside the visible range", () => {
    const marks = selectTimeAxisMarks(AT_10 - 1, AT_11 + 1, 600, 30);
    expect(marks.every((m) => m.time >= AT_10 - 1 && m.time <= AT_11 + 1)).toBe(true);
  });

  it("drops marks instead of overlapping them on a narrow zoom", () => {
    const hour = AT_11 - AT_10;
    const wide = selectTimeAxisMarks(AT_10, AT_11, 1200, 1);
    const narrow = selectTimeAxisMarks(AT_10, AT_11, 240, 1);
    expect(narrow.length).toBeLessThan(wide.length);
    expect(wide.length).toBeLessThan(61);
    // Every neighbour is at least the minimum spacing apart in pixels.
    for (let i = 1; i < narrow.length; i++) {
      const gap = ((narrow[i]!.time - narrow[i - 1]!.time) / hour) * 240;
      expect(gap).toBeGreaterThanOrEqual(52);
    }
    expect(narrow[0]?.label).toBe("10:00");
  });

  it("thins 30-minute marks on a zoom too narrow to hold them", () => {
    // 100px for the hour puts each 30-minute mark 50px apart, under the limit.
    const marks = selectTimeAxisMarks(AT_10, AT_11, 100, 30);
    expect(marks.map((m) => m.label)).toEqual(["10:00", "11:00"]);
  });

  it("does nothing when the step is automatic", () => {
    expect(selectTimeAxisMarks(AT_10, AT_11, 600, 0)).toEqual([]);
    expect(selectTimeAxisMarks(AT_10, AT_11, 600, -5)).toEqual([]);
  });

  it("formats minute steps and sub-minute steps", () => {
    expect(formatTimeAxisMark(AT_10, 60)).toBe("10:00");
    expect(formatTimeAxisMark(AT_10 + 30, 30)).toBe("10:00:30");
  });
});

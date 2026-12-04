import { describe, expect, it } from "vitest";
import {
  intervalKey,
  intervalLabel,
  intervalSeconds,
  parseInterval,
  TF_INTERVAL_MS,
  TIMEFRAMES,
  TIMEFRAME_META,
  timeframeMeta,
  timeframeRank,
} from "../pages/trading/constants.ts";
import { visibleOnInterval } from "../pages/trading/indicator-visibility.ts";
import { toggleFavorite, toggleFavoriteKeepingActive, parseFavorites, serializeFavorites } from "../pages/trading/timeframe-favorites.ts";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import type { IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import type { Timeframe } from "../pages/trading/constants.ts";

/**
 * The interval ladder is the single source for ordering and bar maths. Seconds
 * are absent until an adapter serves sub-minute bars, so this also pins the
 * current order.
 */
describe("timeframe table", () => {
  it("derives rank, labels and milliseconds from one ordered table", () => {
    expect(TIMEFRAMES).toEqual(["1m", "5m", "15m", "30m", "1h", "4h", "1d", "1w"]);
    TIMEFRAME_META.forEach((meta, index) => {
      expect(meta.rank).toBe(index);
      expect(meta.label.length).toBeGreaterThan(0);
      expect(TF_INTERVAL_MS[meta.tf]).toBe(meta.seconds * 1000);
    });
    const seconds = TIMEFRAME_META.map((meta) => meta.seconds);
    expect(seconds).toEqual([...seconds].sort((a, b) => a - b));
  });

  it("ranks unknown intervals below the ladder", () => {
    expect(timeframeRank("1m")).toBe(0);
    expect(timeframeRank("1w")).toBe(7);
    expect(timeframeRank("2h")).toBe(-1);
  });

  it("parses every interval unit", () => {
    expect(parseInterval("500t")).toEqual({ tf: "500t", unit: "tick", step: 500 });
    expect(parseInterval("30s")).toEqual({ tf: "30s", unit: "sec", step: 30 });
    expect(parseInterval("45m")).toEqual({ tf: "45m", unit: "min", step: 45 });
    expect(parseInterval("8h")).toEqual({ tf: "8h", unit: "hour", step: 8 });
    expect(parseInterval("3d")).toEqual({ tf: "3d", unit: "day", step: 3 });
    expect(parseInterval("3M")).toEqual({ tf: "3M", unit: "month", step: 3 });
    expect(parseInterval("1y")).toEqual({ tf: "1y", unit: "year", step: 1 });
    expect(parseInterval("M3")).toBeNull();
    expect(parseInterval("0m")).toBeNull();
    expect(parseInterval("bogus")).toBeNull();
  });

  it("formats and measures custom intervals", () => {
    expect(intervalLabel(1, "min")).toBe("1 minute");
    expect(intervalLabel(5, "min")).toBe("5 minutes");
    expect(intervalLabel(3, "month")).toBe("3 months");
    expect(intervalLabel(1, "tick")).toBe("1 tick");
    expect(intervalKey(8, "hour")).toBe("8h");
    expect(intervalKey(1, "month")).toBe("1M");
    expect(intervalSeconds({ tf: "8h", unit: "hour", step: 8 })).toBe(28_800);
  });

  it("describes an interval outside the default ladder", () => {
    const meta = timeframeMeta("2h");
    expect(meta).toMatchObject({ tf: "2h", unit: "hour", step: 2, seconds: 7_200, rank: -1 });
    expect(meta.label).toBe("2 hours");
  });
});

describe("indicator visibility on intervals", () => {
  const withIntervals = (intervals: IndicatorInstance["intervals"]) => ({
    ...createInstance("RSI")!,
    intervals,
  });

  it("shows current and slower intervals for `currentAndAbove`", () => {
    const rsi = withIntervals({ mode: "currentAndAbove", base: "15m" });
    expect(visibleOnInterval(rsi, "15m")).toBe(true);
    expect(visibleOnInterval(rsi, "1d")).toBe(true);
    expect(visibleOnInterval(rsi, "5m")).toBe(false);
  });

  it("shows current and faster intervals for `currentAndBelow`", () => {
    const rsi = withIntervals({ mode: "currentAndBelow", base: "15m" });
    expect(visibleOnInterval(rsi, "1m")).toBe(true);
    expect(visibleOnInterval(rsi, "15m")).toBe(true);
    expect(visibleOnInterval(rsi, "1h")).toBe(false);
  });

  it("shows only the base interval for `currentOnly`", () => {
    const rsi = withIntervals({ mode: "currentOnly", base: "15m" });
    expect(visibleOnInterval(rsi, "15m")).toBe(true);
    expect(visibleOnInterval(rsi, "30m")).toBe(false);
  });

  it("shows every interval when unset or `all`", () => {
    expect(visibleOnInterval(createInstance("RSI")!, "1w")).toBe(true);
    expect(visibleOnInterval(withIntervals({ mode: "all", base: "1m" }), "1w")).toBe(true);
  });
});

describe("timeframe favourites", () => {
  it("toggles a copy in ladder order without mutating the input", () => {
    const original: Timeframe[] = ["1m"];
    expect(toggleFavorite(original, "1m")).toEqual([]);
    expect(toggleFavorite(original, "1h")).toEqual(["1m", "1h"]);
    expect(original).toEqual(["1m"]);
  });

  it("never removes the interval the chart is on", () => {
    const current: Timeframe[] = ["1m", "15m"];
    expect(toggleFavoriteKeepingActive(current, "15m", "15m")).toEqual(["1m", "15m"]);
    // Adding the active interval is allowed; only removal is refused.
    expect(toggleFavoriteKeepingActive(["1m"], "15m", "15m")).toEqual(["1m", "15m"]);
    expect(toggleFavoriteKeepingActive(current, "1m", "15m")).toEqual(["15m"]);
  });

  it("falls back to all eight intervals when storage is missing or corrupt", () => {
    expect(parseFavorites(null)).toEqual([...TIMEFRAMES]);
    expect(parseFavorites("{not json")).toEqual([...TIMEFRAMES]);
    expect(parseFavorites('"1m"')).toEqual([...TIMEFRAMES]);
  });

  it("keeps only known intervals, deduplicated and ladder-ordered", () => {
    expect(parseFavorites('["1h","bogus","1m","1h"]')).toEqual(["1m", "1h"]);
    expect(parseFavorites("[]")).toEqual([]);
    expect(parseFavorites(serializeFavorites(["1d", "5m"]))).toEqual(["5m", "1d"]);
  });
});

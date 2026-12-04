import { describe, expect, it } from "vitest";
import {
  DEFAULT_TIMEFRAMES,
  intervalKey,
  intervalMenu,
  isIntervalServed,
  intervalLabel,
  intervalSeconds,
  parseInterval,
  TF_INTERVAL_MS,
  TIMEFRAMES,
  TIMEFRAME_META,
  timeframeMeta,
  timeframeRank,
} from "../pages/trading/constants.ts";
import { addCustomInterval, parseCustomIntervals } from "../pages/trading/custom-intervals.ts";
import { visibleOnInterval } from "../pages/trading/indicator-visibility.ts";
import { toggleFavorite, toggleFavoriteKeepingActive, parseFavorites, serializeFavorites } from "../pages/trading/timeframe-favorites.ts";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import type { IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import type { Timeframe } from "../pages/trading/constants.ts";

/**
 * The interval ladder is the single source for ordering and bar maths, and it
 * lists every interval the picker shows — a feed serves a subset.
 */
describe("timeframe table", () => {
  it("derives rank, labels and milliseconds from one ordered table", () => {
    TIMEFRAME_META.forEach((meta, index) => {
      expect(meta.rank).toBe(index);
      expect(meta.label.length).toBeGreaterThan(0);
      expect(TF_INTERVAL_MS[meta.tf]).toBe(meta.seconds * 1000);
    });
    const seconds = TIMEFRAME_META.map((meta) => meta.seconds);
    expect(seconds).toEqual([...seconds].sort((a, b) => a - b));
  });

  it("lists the whole ladder, fastest first", () => {
    expect(TIMEFRAMES.slice(0, 8)).toEqual([
      "1t", "5t", "10t", "25t", "50t", "100t", "500t", "1000t",
    ]);
    expect(TIMEFRAMES).toEqual(expect.arrayContaining([
      "1s", "3s", "5s", "10s", "15s", "30s", "45s",
      "1m", "3m", "5m", "15m", "30m", "45m",
      "1h", "2h", "3h", "4h", "8h",
      "1d", "1w", "1M", "3M",
    ]));
  });

  it("keeps the old eight as the default toolbar favourites", () => {
    expect(DEFAULT_TIMEFRAMES).toEqual(["1m", "5m", "15m", "30m", "1h", "4h", "1d", "1w"]);
    for (const tf of DEFAULT_TIMEFRAMES) expect(TIMEFRAMES).toContain(tf);
  });

  it("ranks every ladder key and rejects an unlisted one", () => {
    expect(timeframeRank("1m")).toBe(TIMEFRAMES.indexOf("1m"));
    expect(timeframeRank("1w")).toBe(TIMEFRAMES.indexOf("1w"));
    expect(timeframeRank("7m")).toBe(-1);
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

  it("describes an interval outside the ladder by parsing its key", () => {
    const meta = timeframeMeta("7m");
    expect(meta).toMatchObject({ tf: "7m", unit: "min", step: 7, seconds: 420, rank: -1 });
    expect(meta.label).toBe("7 minutes");
  });
});

describe("custom intervals", () => {
  it("keeps only parseable, non-built-in keys, fastest first", () => {
    // 2s, 7m, 12h and 5M are not built in; 1h is, so it is dropped.
    expect(parseCustomIntervals('["7m","bogus","1h","7m","5M","2s"]')).toEqual([
      "2s",
      "7m",
      "5M",
    ]);
  });

  it("reads nothing from corrupt or missing storage", () => {
    expect(parseCustomIntervals(null)).toEqual([]);
    expect(parseCustomIntervals("{not json")).toEqual([]);
    expect(parseCustomIntervals('"1m"')).toEqual([]);
  });

  it("appends an interval without mutating or duplicating", () => {
    const original: Timeframe[] = ["7m"];
    expect(addCustomInterval(original, "12h")).toEqual(["7m", "12h"]);
    expect(addCustomInterval(original, "7m")).toEqual(["7m"]);
    expect(addCustomInterval(original, "1m")).toEqual(["7m"]);
    expect(original).toEqual(["7m"]);
  });

  it("joins the picker in bar-length order", () => {
    const menu = intervalMenu(["7m", "12h"]);
    const keys = menu.map((meta) => meta.tf);
    expect(keys).toContain("7m");
    expect(keys).toContain("12h");
    expect(keys.indexOf("5m")).toBeLessThan(keys.indexOf("7m"));
    expect(keys.indexOf("7m")).toBeLessThan(keys.indexOf("15m"));
    expect(keys.indexOf("8h")).toBeLessThan(keys.indexOf("12h"));
    expect(menu).toHaveLength(TIMEFRAMES.length + 2);
  });
});

describe("interval support", () => {
  const served = ["1m", "5m", "15m", "30m", "1h", "4h", "1d", "1w"];

  it("assumes a feed that declares nothing serves everything", () => {
    expect(isIntervalServed("500t", undefined)).toBe(true);
    expect(isIntervalServed("3M", undefined)).toBe(true);
  });

  it("refuses an interval outside the declared list", () => {
    expect(isIntervalServed("1m", served)).toBe(true);
    expect(isIntervalServed("3m", served)).toBe(false);
    expect(isIntervalServed("500t", served)).toBe(false);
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

  it("falls back to the eight defaults when storage is missing or corrupt", () => {
    expect(parseFavorites(null)).toEqual([...DEFAULT_TIMEFRAMES]);
    expect(parseFavorites("{not json")).toEqual([...DEFAULT_TIMEFRAMES]);
    expect(parseFavorites('"1m"')).toEqual([...DEFAULT_TIMEFRAMES]);
  });

  it("keeps only known intervals, deduplicated and ladder-ordered", () => {
    expect(parseFavorites('["1h","bogus","1m","1h"]')).toEqual(["1m", "1h"]);
    expect(parseFavorites("[]")).toEqual([]);
    expect(parseFavorites(serializeFavorites(["1d", "5m"]))).toEqual(["5m", "1d"]);
  });
});

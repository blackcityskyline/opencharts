import { describe, expect, it } from "vitest";
import {
  TF_INTERVAL_MS,
  TIMEFRAMES,
  TIMEFRAME_META,
  timeframeRank,
} from "../pages/trading/constants.ts";
import { visibleOnInterval } from "../pages/trading/indicator-visibility.ts";
import { toggleFavorite } from "../pages/trading/timeframe-favorites.ts";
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
  it("toggles a copy without mutating the current set", () => {
    const original: ReadonlySet<Timeframe> = new Set(["1m"]);
    const removed = toggleFavorite(original, "1m");
    expect([...removed]).toEqual([]);
    expect([...original]).toEqual(["1m"]);
    const added = toggleFavorite(original, "1h");
    expect([...added].sort()).toEqual(["1h", "1m"]);
    expect([...original]).toEqual(["1m"]);
  });
});

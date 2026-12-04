import { describe, expect, it } from "vitest";
import type { Candle } from "../services/schemas.ts";
import {
  aggregateCandles,
  baseIntervalFor,
  bucketStart,
  isIntervalChartable,
} from "../pages/trading/interval-resample.ts";

// A feed without the in-between hours, so they have to be aggregated.
const served = ["5s", "10s", "15s", "30s", "1m", "5m", "15m", "30m", "1h", "4h", "1d", "1w", "1M"];

const candle = (time: number, o: number, h: number, l: number, c: number, v: number): Candle => ({
  time,
  open: o,
  high: h,
  low: l,
  close: c,
  volume: v,
});

describe("resample base", () => {
  it("picks the largest served interval that divides the target", () => {
    expect(baseIntervalFor("3m", served)).toBe("1m");
    expect(baseIntervalFor("45m", served)).toBe("15m");
    expect(baseIntervalFor("2h", served)).toBe("1h");
    expect(baseIntervalFor("8h", served)).toBe("4h");
    expect(baseIntervalFor("3M", served)).toBe("1M");
  });

  it("refuses to split a coarse bar or invent ticks", () => {
    expect(baseIntervalFor("1s", served)).toBeNull();
    expect(baseIntervalFor("1m", served)).toBeNull();
    expect(baseIntervalFor("500t", served)).toBeNull();
    expect(baseIntervalFor("3m", undefined)).toBeNull();
  });

  it("says what the chart can draw", () => {
    expect(isIntervalChartable("1m", served)).toBe(true);
    expect(isIntervalChartable("45m", served)).toBe(true);
    expect(isIntervalChartable("500t", served)).toBe(false);
    expect(isIntervalChartable("500t", undefined)).toBe(true);
  });
});

describe("bucket start", () => {
  it("floors fixed steps from the epoch", () => {
    expect(bucketStart("5m", 1_000)).toBe(900);
    expect(bucketStart("1d", 86_400 * 3 + 5)).toBe(86_400 * 3);
  });

  it("starts months on the calendar boundary, not 30 days after the epoch", () => {
    const feb15 = Date.UTC(2026, 1, 15, 12) / 1000;
    expect(bucketStart("1M", feb15)).toBe(Date.UTC(2026, 1, 1) / 1000);
    expect(bucketStart("3M", feb15)).toBe(Date.UTC(2026, 0, 1) / 1000);
    const may20 = Date.UTC(2026, 4, 20) / 1000;
    expect(bucketStart("3M", may20)).toBe(Date.UTC(2026, 3, 1) / 1000);
  });
});

describe("aggregate", () => {
  it("merges fine bars into one open/close/extremes/sum", () => {
    const bars = [
      candle(0, 10, 12, 9, 11, 1),
      candle(60, 11, 15, 10, 14, 2),
      candle(120, 14, 14, 8, 9, 3),
      candle(180, 9, 13, 9, 12, 4),
      candle(240, 12, 13, 11, 12, 5),
      candle(300, 12, 20, 12, 19, 6),
    ];
    const fiveMinute = aggregateCandles(bars, "5m");
    expect(fiveMinute).toHaveLength(2);
    expect(fiveMinute[0]).toEqual({ time: 0, open: 10, high: 15, low: 8, close: 12, volume: 15 });
    expect(fiveMinute[1]).toEqual({ time: 300, open: 12, high: 20, low: 12, close: 19, volume: 6 });
  });
});

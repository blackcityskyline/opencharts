import { describe, expect, it } from "vitest";
import {
  anchoredVwap,
  fixedRangeVolumeProfile,
  isTickVolumeSource,
  volumeLabel,
  type CandleData,
} from "../lib/indicators.ts";

function candle(time: number, low: number, high: number, close: number, volume: number): CandleData {
  return { time, open: close, high, low, close, volume };
}

describe("61.16 fixed-range volume profile and anchored VWAP", () => {
  it("puts the POC in the bin with the most volume", () => {
    const candles = [
      candle(1, 0, 2, 1, 10),
      candle(2, 2, 4, 3, 30),
      candle(3, 4, 6, 5, 10),
      candle(4, 6, 8, 7, 5),
      candle(5, 8, 10, 9, 5),
    ];
    const profile = fixedRangeVolumeProfile(candles, { low: 0, high: 10, bins: 5 });
    const max = Math.max(...profile.bins.map((bin) => bin.volume));
    const pocBin = profile.bins[profile.pocBin];
    expect(pocBin!.volume).toBe(max);
    expect(profile.poc).toBeCloseTo((pocBin!.low + pocBin!.high) / 2, 10);
    expect(profile.pocLow).toBe(2);
    expect(profile.pocHigh).toBe(4);
  });

  it("expands the value area to at least 70% around the POC", () => {
    const candles = [
      candle(1, 0, 2, 1, 10),
      candle(2, 2, 4, 3, 30),
      candle(3, 4, 6, 5, 10),
      candle(4, 6, 8, 7, 5),
      candle(5, 8, 10, 9, 5),
    ];
    const profile = fixedRangeVolumeProfile(candles, {
      low: 0,
      high: 10,
      bins: 5,
      valueArea: 0.7,
    });
    expect(profile.totalVolume).toBe(60);
    const area = profile.bins
      .filter((bin) => bin.inValueArea)
      .reduce((sum, bin) => sum + bin.volume, 0);
    expect(area).toBeGreaterThanOrEqual(profile.totalVolume * 0.7);
    expect(profile.vah).toBeGreaterThanOrEqual(profile.poc);
    expect(profile.val).toBeLessThanOrEqual(profile.poc);
    expect(profile.val).toBeLessThanOrEqual(profile.vah);
  });

  it("labels volume as tick volume only for tick-volume sources", () => {
    expect(isTickVolumeSource("oanda")).toBe(true);
    expect(isTickVolumeSource("ctrader")).toBe(true);
    expect(isTickVolumeSource("binance")).toBe(false);
    expect(volumeLabel(true)).toBe("tick volume");
    expect(volumeLabel(false)).toBe("volume");
    const profile = fixedRangeVolumeProfile([candle(1, 1, 2, 1.5, 5)], {
      low: 0,
      high: 3,
      tickVolume: true,
    });
    expect(profile.volumeLabel).toBe("tick volume");
  });

  it("computes anchored VWAP from the anchor bar by hand", () => {
    const candles = [
      candle(10, 9, 11, 10, 10),
      candle(20, 10, 12, 11, 20),
      candle(30, 11, 13, 12, 30),
    ];
    const series = anchoredVwap(candles, 20);
    expect(series).toEqual([
      { time: 20, value: 11 },
      { time: 30, value: 11.6 },
    ]);
    // A later anchor discards earlier bars.
    expect(anchoredVwap(candles, 25)).toEqual([{ time: 30, value: 12 }]);
    expect(anchoredVwap(candles, 100)).toEqual([]);
  });
});

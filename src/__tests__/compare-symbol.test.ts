import { describe, expect, it } from "vitest";
import {
  compareSymbolPercent,
  compareSymbolSupported,
  firstVisibleBaseIndex,
  normalizeFromFirstVisible,
} from "../lib/compare-symbol.ts";

const bar = (time: number, close: number) => ({
  time,
  open: close,
  high: close + 1,
  low: close - 1,
  close,
  volume: 1,
});

describe("61.17 compare symbol overlay", () => {
  it("starts both series at 0% on the first visible bar", () => {
    const base = [bar(1, 100), bar(2, 110), bar(3, 121)];
    const other = [bar(1, 50), bar(2, 45), bar(3, 54)];
    const { base: a, compare: b } = compareSymbolPercent(base, other, 2);
    expect(a[0]).toEqual({ time: 2, percent: 0 });
    expect(b[0]).toEqual({ time: 2, percent: 0 });
    expect(a[1]!.percent).toBeCloseTo(10, 10);
    expect(b[1]!.percent).toBeCloseTo(20, 10);
  });

  it("re-bases when the visible window scrolls", () => {
    const base = [bar(1, 100), bar(2, 110), bar(3, 121)];
    const other = [bar(1, 50), bar(2, 45), bar(3, 54)];
    const scrolled = compareSymbolPercent(base, other, 3);
    expect(scrolled.base).toEqual([{ time: 3, percent: 0 }]);
    expect(scrolled.compare).toEqual([{ time: 3, percent: 0 }]);
    expect(normalizeFromFirstVisible(base, 2).map((point) => point.percent)).toEqual([0, 10]);
  });

  it("aligns a sparse compare symbol to the base first visible bar", () => {
    const base = [bar(2, 100), bar(3, 110), bar(4, 121)];
    const other = [bar(1, 50), bar(4, 60)];
    const result = compareSymbolPercent(base, other, 2);
    expect(result.compare[0]).toEqual({ time: 2, percent: 0 });
    expect(result.compare.at(-1)).toEqual({ time: 4, percent: 20 });
  });

  it("is unsupported on Renko charts", () => {
    expect(compareSymbolSupported("renko")).toBe(false);
    expect(compareSymbolSupported("Renko")).toBe(false);
    expect(compareSymbolSupported("candlestick")).toBe(true);
    expect(compareSymbolSupported(undefined)).toBe(true);
  });

  it("uses the floor logical index for a partially visible first bar", () => {
    expect(firstVisibleBaseIndex(2.3, 5)).toBe(2);
    expect(firstVisibleBaseIndex(-1, 5)).toBe(0);
    expect(firstVisibleBaseIndex(9, 5)).toBe(4);
  });

  it("handles a zero reference close without NaN", () => {
    expect(normalizeFromFirstVisible([bar(1, 0), bar(2, 5)], 1)).toEqual([
      { time: 1, percent: 0 },
      { time: 2, percent: 0 },
    ]);
  });
});

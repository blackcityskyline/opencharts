import { describe, expect, it, vi } from "vitest";
import type { Logical } from "lightweight-charts";

import { BandsIndicator } from "../lib/chart-plugins/bands-indicator/bands-indicator.ts";
import { ClosestTimeIndexFinder } from "../lib/chart-plugins/helpers/closest-index.ts";
import { UpperLowerInRange } from "../lib/chart-plugins/helpers/min-max-in-range.ts";

function attach(indicator: BandsIndicator, data: unknown[]) {
  const timeScale = {
    coordinateToTime: () => null,
    logicalToCoordinate: () => null,
    timeToCoordinate: () => null,
  };
  const series = {
    data: () => data,
    subscribeDataChanged: vi.fn(),
    unsubscribeDataChanged: vi.fn(),
    priceToCoordinate: () => null,
  };
  indicator.attached({
    chart: { timeScale: () => timeScale } as never,
    series: series as never,
    requestUpdate: () => {},
  } as never);
  return series;
}

describe("bands indicator empty and invalid data", () => {
  it("returns no autoscale range for an empty series", () => {
    const indicator = new BandsIndicator();
    attach(indicator, []);
    expect(() => indicator.autoscaleInfo(0 as Logical, 10 as Logical)).not.toThrow();
    expect(indicator.autoscaleInfo(0 as Logical, 10 as Logical)).toBeNull();
  });

  it("ignores non-finite prices", () => {
    const indicator = new BandsIndicator();
    attach(indicator, [
      { time: 1, close: Number.NaN },
      { time: 2, value: Number.POSITIVE_INFINITY },
    ]);
    expect(indicator.autoscaleInfo(0 as Logical, 10 as Logical)).toBeNull();
  });

  it("draws nothing instead of crashing on an empty pane view", () => {
    const OriginalPath2D = globalThis.Path2D;
    class FakePath2D {
      moveTo() {}
      lineTo() {}
      closePath() {}
    }
    vi.stubGlobal("Path2D", FakePath2D);
    try {
      const indicator = new BandsIndicator();
      attach(indicator, []);
      indicator.updateAllViews();
      const renderer = indicator.paneViews()[0]!.renderer();
      const context = {
        scale: () => {},
        beginPath: () => {},
        stroke: () => {},
        fill: () => {},
      };
      const target = {
        useBitmapCoordinateSpace: (cb: (scope: unknown) => void) =>
          cb({ context, horizontalPixelRatio: 1, verticalPixelRatio: 1 }),
      };
      expect(() => renderer.drawBackground?.(target as never)).not.toThrow();
    } finally {
      if (OriginalPath2D) vi.stubGlobal("Path2D", OriginalPath2D);
      else vi.unstubAllGlobals();
    }
  });

  it("keeps helper lookups safe on empty or out-of-range input", () => {
    const finder = new ClosestTimeIndexFinder([]);
    expect(() => finder.findClosestIndex(10, "left")).not.toThrow();
    expect(finder.findClosestIndex(10, "right")).toBe(0);

    const empty = new UpperLowerInRange([], 4);
    expect(empty.getMinMax(0, 0)).toBeNull();

    const range = new UpperLowerInRange(
      [
        { lower: 1, upper: 2 },
        { lower: 0, upper: 3 },
      ],
      4,
    );
    expect(range.getMinMax(0, 1)).toEqual({ lower: 0, upper: 3 });
    expect(range.getMinMax(5, 9)).toBeNull();
    expect(range.getMinMax(1, 0)).toEqual({ lower: 0, upper: 3 });
  });
});

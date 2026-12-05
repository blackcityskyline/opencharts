import { describe, expect, it } from "vitest";
import * as layout from "../pages/trading/pane-layout.ts";
import { fitPaneHeights, MIN_PRICE_PANE_HEIGHT } from "../pages/trading/pane-layout.ts";

describe("pane height budget", () => {
  it("gives the candles everything the panes leave", () => {
    const fit = fitPaneHeights(600, [140]);
    expect(fit.heights).toEqual([140]);
    expect(fit.priceHeight).toBe(600 - 28 - 140);
  });

  it("shrinks panes to 55% of the chart instead of starving the candles", () => {
    const fit = fitPaneHeights(600, [400, 300]);
    expect(fit.heights[0]).toBeCloseTo(330 * (400 / 700));
    expect(fit.heights[1]).toBeCloseTo(330 * (300 / 700));
    expect(fit.priceHeight).toBe(600 - 28 - 330);
  });

  it("keeps the 80px price pane on a short chart", () => {
    const fit = fitPaneHeights(200, [140]);
    expect(fit.priceHeight).toBe(MIN_PRICE_PANE_HEIGHT);
    expect(fit.heights[0]).toBe(200 - 28 - MIN_PRICE_PANE_HEIGHT);
    // The two rules share the space: prices + panes + time scale fit exactly.
    expect(fit.priceHeight + fit.heights[0]! + 28).toBe(200);
  });

  it("leaves the whole chart to the candles when no pane is open", () => {
    expect(fitPaneHeights(600, [])).toEqual({ priceHeight: 572, heights: [] });
  });

  it("never lets the panes win on a chart shorter than the minimum", () => {
    const fit = fitPaneHeights(100, [140]);
    expect(fit.priceHeight).toBe(MIN_PRICE_PANE_HEIGHT);
    expect(fit.heights[0]).toBe(0);
  });

  it("has no pane resize for the value axis: that gesture zooms the scale", () => {
    // The axis drag belongs to the library's price-scale zoom on every pane.
    expect("splitPaneStretch" in layout).toBe(false);
    expect("MIN_INDICATOR_PANE_HEIGHT" in layout).toBe(false);
  });
});

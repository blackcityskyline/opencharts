/**
 * Chart pane budget.
 *
 * The candles keep most of the height: indicator panes may take at most 55% of
 * the chart, and the price pane never drops below a usable minimum. Both rules
 * apply when panes are rebuilt and after the user drags a separator.
 */

/** Strip the time scale needs at the bottom of the chart. */
export const TIME_SCALE_HEIGHT = 28;
/** Smallest price pane the candles stay readable in. */
export const MIN_PRICE_PANE_HEIGHT = 80;
/** Share of the chart indicator panes may occupy together. */
export const MAX_PANE_SHARE = 0.55;
/** Smallest indicator pane the axis drag may leave behind. */
export const MIN_INDICATOR_PANE_HEIGHT = 30;

export interface PaneFit {
  /** Height to give the price pane. */
  priceHeight: number;
  /** Height to give each requested pane, in the same order. */
  heights: number[];
}

export function fitPaneHeights(chartHeight: number, requested: readonly number[]): PaneFit {
  const sum = requested.reduce((total, height) => total + height, 0);
  const available = Math.max(0, chartHeight - TIME_SCALE_HEIGHT - MIN_PRICE_PANE_HEIGHT);
  const budget = Math.min(chartHeight * MAX_PANE_SHARE, available);
  const scale = sum > budget && sum > 0 ? budget / sum : 1;
  const heights = requested.map((height) => height * scale);
  const used = heights.reduce((total, height) => total + height, 0);
  const priceHeight = Math.max(
    MIN_PRICE_PANE_HEIGHT,
    chartHeight - TIME_SCALE_HEIGHT - used,
  );
  return { priceHeight, heights };
}

/**
 * Stretch factors after dragging an indicator pane's value axis.
 *
 * The pane grows by the drag and the price pane gives the same amount back, so
 * every other pane keeps its share. Both stop at their minimum. Values are in
 * stretch space (the same units as `IPaneApi.setStretchFactor`).
 */
export function splitPaneStretch(
  pane: number,
  price: number,
  delta: number,
  minPane: number,
  minPrice: number,
): { pane: number; price: number } {
  const maxPane = Math.max(minPane, pane + price - minPrice);
  const nextPane = Math.min(Math.max(pane + delta, minPane), maxPane);
  return { pane: nextPane, price: pane + price - nextPane };
}

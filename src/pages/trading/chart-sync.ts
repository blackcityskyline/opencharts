import type { IRange, ISeriesApi, Time } from "lightweight-charts";

/**
 * Crosshair/range fan-out for the chart grid (ROADMAP 61.7). Pure over an
 * interface so the fan-out is testable without a canvas.
 *
 * The range is a *time* range, not a logical one: cells on different intervals
 * hold different bars, so a bar index would land on another date in every cell
 * but the source.
 */
export interface SyncChart {
  chart: {
    setCrosshairPosition: (price: number, time: Time, series: ISeriesApi<"Candlestick">) => void;
    clearCrosshairPosition: () => void;
    timeScale: () => {
      width: () => number;
      setVisibleRange: (range: IRange<Time>) => void;
    };
  };
  series: ISeriesApi<"Candlestick">;
}

/** Move every other chart's crosshair to the source's time and price. */
export function broadcastCrosshair(
  charts: Map<string, SyncChart>,
  sourceId: string,
  time: Time | null,
  price: number | null,
): void {
  for (const [id, other] of charts) {
    if (id === sourceId) continue;
    if (!other.chart.timeScale().width()) continue;
    if (time == null || price == null) other.chart.clearCrosshairPosition();
    else other.chart.setCrosshairPosition(price, time, other.series);
  }
}

/**
 * Set every other chart's visible time range.
 *
 * A chart that has no bars in that window (a cell whose fetch is still in
 * flight, or a symbol that does not trade those dates) cannot represent the
 * range and lightweight-charts throws "Value is null" rather than ignoring it.
 * Skipping that one cell is right: the next pan syncs it.
 */
export function broadcastRange(
  charts: Map<string, SyncChart>,
  sourceId: string,
  range: IRange<Time> | null,
): void {
  if (!range || range.from == null || range.to == null) return;
  for (const [id, other] of charts) {
    if (id === sourceId) continue;
    if (!other.chart.timeScale().width()) continue;
    try {
      other.chart.timeScale().setVisibleRange(range);
    } catch {
      // No data in that window yet; leave this cell where it is.
    }
  }
}

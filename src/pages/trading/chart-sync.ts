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
      /** With `findNearest`, the closest bar (another interval rarely holds
       *  the source's exact time). */
      timeToIndex: (time: Time, findNearest?: boolean) => number | null;
    };
  };
  series: ISeriesApi<"Candlestick">;
  /** The cell's symbol (61.18): a price from another symbol is meaningless
   *  here, so the fan-out compares symbols before sending one. */
  symbol?: string;
}

/**
 * Move every other chart's crosshair to the source's position.
 *
 * On the same symbol the source's price travels with the time. On a different
 * symbol only the time travels (61.18): the target is anchored on its own bar
 * at that time, so the source's price never lands on a chart it does not
 * belong to. A target with no bar at that time is left alone.
 */
export function broadcastCrosshair(
  charts: Map<string, SyncChart>,
  sourceId: string,
  time: Time | null,
  price: number | null,
): void {
  const sourceSymbol = charts.get(sourceId)?.symbol;
  for (const [id, other] of charts) {
    if (id === sourceId) continue;
    if (!other.chart.timeScale().width()) continue;
    if (time == null) {
      other.chart.clearCrosshairPosition();
      continue;
    }
    // Only a known-equal symbol may receive the source price; an unknown one
    // takes the time-only path rather than leaking it.
    if (sourceSymbol !== undefined && other.symbol === sourceSymbol) {
      if (price == null) other.chart.clearCrosshairPosition();
      else other.chart.setCrosshairPosition(price, time, other.series);
      continue;
    }
    const index = other.chart.timeScale().timeToIndex(time, true);
    const bar = index == null ? null : other.series.dataByIndex(index);
    // A whitespace bar carries no price to anchor on.
    const close = bar && "close" in bar ? bar.close : undefined;
    if (typeof close === "number") other.chart.setCrosshairPosition(close, time, other.series);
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

/** Compare a second instrument over the chart in percent from the first visible bar (61.17). */

export interface CompareBar {
  time: number;
  close: number;
}

export interface ComparePoint {
  time: number;
  percent: number;
}

export interface CompareSymbolSeries {
  base: ComparePoint[];
  compare: ComparePoint[];
}

/** Percent change from the first bar at or after `fromTime`, 0% there. */
export function normalizeFromFirstVisible(
  bars: readonly CompareBar[],
  fromTime: number,
): ComparePoint[] {
  const visible = bars.filter((bar) => bar.time >= fromTime);
  if (visible.length === 0) return [];
  const first = visible[0]!.close;
  if (!Number.isFinite(first) || first === 0) {
    return visible.map((bar) => ({ time: bar.time, percent: 0 }));
  }
  return visible.map((bar) => ({
    time: bar.time,
    percent: ((bar.close - first) / first) * 100,
  }));
}

/** Both series normalized to 0% at the same visible-window start. */
export function compareSymbolPercent(
  base: readonly CompareBar[],
  compare: readonly CompareBar[],
  fromTime: number,
): CompareSymbolSeries {
  return {
    base: normalizeFromFirstVisible(base, fromTime),
    compare: normalizeFromFirstVisible(compare, fromTime),
  };
}

/** Renko charts are explicitly out of scope for the compare overlay. */
export function compareSymbolSupported(chartType: string | undefined): boolean {
  return (chartType ?? "candlestick").toLowerCase() !== "renko";
}

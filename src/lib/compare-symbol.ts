/** Compare a second instrument over the chart in percent from the first visible bar (61.17). */

export interface CompareBar {
  time: number;
  close: number;
}

interface ComparePoint {
  time: number;
  percent: number;
}

interface CompareSymbolSeries {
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
  const basePoints = normalizeFromFirstVisible(base, fromTime);
  if (basePoints.length === 0) return { base: basePoints, compare: [] };
  const firstTime = basePoints[0]!.time;
  let referenceIndex = -1;
  for (let index = 0; index < compare.length; index += 1) {
    if (compare[index]!.time <= firstTime) referenceIndex = index;
    else break;
  }
  if (referenceIndex < 0) {
    referenceIndex = compare.findIndex((bar) => bar.time >= firstTime);
  }
  if (referenceIndex < 0) return { base: basePoints, compare: [] };
  const reference = compare[referenceIndex]!.close;
  const comparePoints: ComparePoint[] = [];
  let cursor = referenceIndex;
  for (const point of basePoints) {
    while (cursor + 1 < compare.length && compare[cursor + 1]!.time <= point.time) cursor += 1;
    const close = compare[cursor]!.close;
    comparePoints.push({
      time: point.time,
      percent: !Number.isFinite(reference) || reference === 0 || !Number.isFinite(close)
        ? 0
        : ((close - reference) / reference) * 100,
    });
  }
  return { base: basePoints, compare: comparePoints };
}

/** Index of the first bar intersecting a logical visible range's left edge. */
export function firstVisibleBaseIndex(from: number, length: number): number {
  return Math.max(0, Math.min(length - 1, Math.floor(from)));
}

/** Renko charts are explicitly out of scope for the compare overlay. */
export function compareSymbolSupported(chartType: string | undefined): boolean {
  return (chartType ?? "candlestick").toLowerCase() !== "renko";
}

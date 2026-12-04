import type { Candle } from "../../services/schemas.ts";
import { isIntervalServed, parseInterval, timeframeMeta, type Timeframe } from "./constants.ts";

/**
 * Build an interval the feed does not serve out of one it does.
 *
 * A source returns bars at a few sizes; the picker offers many more. Aggregating
 * a finer base (5m → 45m) is exact, so only that direction is allowed —
 * splitting a coarse bar would invent data.
 */
export function baseIntervalFor(
  tf: string,
  served: readonly string[] | undefined,
): Timeframe | null {
  if (isIntervalServed(tf, served)) return null;
  const target = parseInterval(tf);
  if (!target || target.unit === "tick") return null;
  const targetSeconds = timeframeMeta(tf).seconds;
  let best: { tf: string; seconds: number } | null = null;
  for (const key of served ?? []) {
    const spec = parseInterval(key);
    if (!spec || spec.unit === "tick") continue;
    const seconds = timeframeMeta(key).seconds;
    if (seconds <= 0 || seconds >= targetSeconds) continue;
    if (targetSeconds % seconds !== 0) continue;
    if (best == null || seconds > best.seconds) best = { tf: key, seconds };
  }
  return best?.tf ?? null;
}

/**
 * Whether the chart can show this interval at all: the feed serves it directly,
 * or a finer served bar can be aggregated into it. Ticks need a tick feed.
 */
export function isIntervalChartable(
  tf: string,
  served: readonly string[] | undefined,
): boolean {
  return isIntervalServed(tf, served) || baseIntervalFor(tf, served) != null;
}

/**
 * The bucket a bar at `timeSec` belongs to, in unix seconds.
 *
 * Fixed steps floor from the epoch. Months and years are calendar units and
 * use the UTC boundary instead, so a 3-month bar starts in January, April,
 * July or October — not 90 days after the epoch.
 */
export function bucketStart(tf: string, timeSec: number): number {
  const spec = parseInterval(tf);
  const seconds = timeframeMeta(tf).seconds;
  if (!spec || seconds <= 0) return Math.floor(timeSec);
  if (spec.unit === "month") {
    const date = new Date(Math.floor(timeSec) * 1000);
    date.setUTCMonth(Math.floor(date.getUTCMonth() / spec.step) * spec.step, 1);
    date.setUTCHours(0, 0, 0, 0);
    return Math.floor(date.getTime() / 1000);
  }
  if (spec.unit === "year") {
    const date = new Date(Math.floor(timeSec) * 1000);
    date.setUTCFullYear(Math.floor(date.getUTCFullYear() / spec.step) * spec.step, 0, 1);
    date.setUTCHours(0, 0, 0, 0);
    return Math.floor(date.getTime() / 1000);
  }
  return Math.floor(timeSec / seconds) * seconds;
}

/** Merge fine bars into `tf` bars: first open, last close, extremes, summed volume. */
export function aggregateCandles(candles: readonly Candle[], tf: string): Candle[] {
  const out: Candle[] = [];
  for (const candle of candles) {
    const time = bucketStart(tf, candle.time);
    const last = out[out.length - 1];
    if (!last || last.time !== time) {
      out.push({ ...candle, time });
      continue;
    }
    last.high = Math.max(last.high, candle.high);
    last.low = Math.min(last.low, candle.low);
    last.close = candle.close;
    last.volume += candle.volume;
  }
  return out;
}

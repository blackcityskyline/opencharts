import type { Candle } from "../../services/schemas.ts";
import { TF_INTERVAL_MS, type Timeframe } from "./constants.ts";

/** Candle timestamps arrive in seconds or milliseconds; buckets work in seconds. */
function timeSec(candle: Candle): number {
  return candle.time >= 1e12 ? Math.floor(candle.time / 1000) : candle.time;
}

/**
 * Aggregate the 1m replay buffer into the chart interval.
 *
 * The caller slices to the playback cursor first, so a partially formed bucket
 * is expected and carries only bars already revealed — no look-ahead.
 */
export function resampleCandles(bars: readonly Candle[], timeframe: Timeframe): Candle[] {
  const intervalSec = (TF_INTERVAL_MS[timeframe] ?? 60_000) / 1000;
  const out: Candle[] = [];
  for (const bar of bars) {
    const sec = timeSec(bar);
    if (!Number.isFinite(sec) || sec <= 0) continue;
    const start = Math.floor(sec / intervalSec) * intervalSec;
    const current = out[out.length - 1];
    if (!current || current.time !== start) {
      out.push({ ...bar, time: start });
      continue;
    }
    current.high = Math.max(current.high, bar.high);
    current.low = Math.min(current.low, bar.low);
    current.close = bar.close;
    current.volume += bar.volume;
  }
  return out;
}

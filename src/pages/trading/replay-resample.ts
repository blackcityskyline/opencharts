import type { Candle } from "../../services/schemas.ts";
import { timeframeMeta, type Timeframe } from "./constants.ts";

/** Candle timestamps arrive in seconds or milliseconds; buckets work in seconds. */
function timeSec(candle: Candle): number {
  return candle.time >= 1e12 ? Math.floor(candle.time / 1000) : candle.time;
}

export interface ReplayBar {
  t: number;
  o: number;
  h: number;
  l: number;
  c: number;
  v: number;
}

/** All replay bars at or before the cursor. Nothing after it ever reaches a chart. */
export function sliceBarsToCursor(buf: readonly ReplayBar[], cursorMs: number | null): Candle[] {
  const cutoff = cursorMs ?? buf[0]?.t ?? 0;
  const out: Candle[] = [];
  for (const bar of buf) {
    if (bar.t > cutoff) break;
    out.push({ time: bar.t, open: bar.o, high: bar.h, low: bar.l, close: bar.c, volume: bar.v });
  }
  return out;
}

/**
 * Aggregate the 1m replay buffer into the chart interval.
 *
 * The caller slices to the playback cursor first, so a partially formed bucket
 * is expected and carries only bars already revealed — no look-ahead.
 */
export function resampleCandles(bars: readonly Candle[], timeframe: Timeframe): Candle[] {
  // Custom and aggregated intervals are not in the ms table, so read the
  // registry the picker uses instead.
  const intervalSec = Math.max(1, timeframeMeta(timeframe).seconds);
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

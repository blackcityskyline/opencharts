import { Stepper, type Anchor, type Bar } from "../../lib/stepper.ts";
import type { Candle } from "../../services/schemas.ts";
import { timeframeMeta, type Timeframe } from "./constants.ts";

/**
 * The replay session buffer is 1-minute history (`getSession` asks the adapter
 * for `1m`), so one replay step is one minute.
 */
export const REPLAY_STEP_SECONDS = 60;

export interface ReplayBar {
  t: number;
  o: number;
  h: number;
  l: number;
  c: number;
  v: number;
}

function step(bar: ReplayBar): Bar {
  return {
    time: Math.floor(bar.t / 1000),
    open: bar.o,
    high: bar.h,
    low: bar.l,
    close: bar.c,
    volume: bar.v,
  };
}

/**
 * The chart's candles up to the replay cursor, built by the stepping engine:
 * the engine decides which chart bars exist, so the forming bar is its forming
 * bar and a closed bar cannot be revised by a later step.
 *
 * Nothing after the cursor is pushed. A chart finer than the session step shows
 * the session's own bars. A malformed step is skipped rather than blanking the
 * session — the session data is not ours to reject wholesale.
 */
export function replayCandles(
  buffer: readonly ReplayBar[],
  cursorMs: number | null,
  timeframe: Timeframe,
  anchor: Anchor = "utc_day",
): Candle[] {
  const chart = Math.max(REPLAY_STEP_SECONDS, timeframeMeta(timeframe).seconds);
  const stepper = new Stepper(REPLAY_STEP_SECONDS, chart, buffer.length + 1, anchor);
  const cutoff = cursorMs ?? buffer[0]?.t ?? 0;
  for (const bar of buffer) {
    if (bar.t > cutoff) break;
    try {
      stepper.push(step(bar));
    } catch {
      continue;
    }
  }
  const closed = stepper.closed();
  const forming = stepper.forming();
  return forming ? [...closed, forming] : closed;
}

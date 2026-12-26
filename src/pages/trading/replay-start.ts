import type { Time } from "lightweight-charts";
import { toLocalDateString } from "../../lib/utils.ts";

/** Session date for a bar timestamp, in the viewer's timezone. */
export function replayDateForBar(barSec: number): string {
  return toLocalDateString(new Date(barSec * 1000));
}

/** Unix seconds for a lightweight-charts time, or null when it cannot be placed. */
export function barTimeToSec(time: Time): number | null {
  if (typeof time === "number") return Number.isFinite(time) ? time : null;
  if (typeof time === "string") {
    const ms = Date.parse(`${time}T00:00:00Z`);
    return Number.isFinite(ms) ? ms / 1000 : null;
  }
  if (typeof time === "object" && time !== null && "year" in time) {
    return Date.UTC(time.year, time.month - 1, time.day) / 1000;
  }
  return null;
}

/** Centre of the bar whose left edge sits at `barLeft`; null when it is off series. */
export function barCenterX(barLeft: number | null, barSpacing: number): number | null {
  if (barLeft == null || !Number.isFinite(barLeft)) return null;
  return barLeft + barSpacing / 2;
}

/**
 * Whole replay steps `elapsedMs` of real time buys at this pace.
 *
 * Playback moves one step at a time, so the cursor always sits on a step
 * boundary: asking for 1 999 ms at one second per step buys one step, not two,
 * and the leftover is carried. A pace change therefore never skips or jumps a
 * step.
 */
export function replaySteps(elapsedMs: number, secondsPerBar: number): number {
  if (!(elapsedMs > 0) || !(secondsPerBar > 0)) return 0;
  return Math.floor(elapsedMs / (secondsPerBar * 1000));
}

/** Bars kept before a random replay start as chart context. */
export const RANDOM_START_CONTEXT_BARS = 50;

/** Uniform pick over bars that have at least 50 earlier bars of context. */
export function randomBarTime(
  bars: ReadonlyArray<{ time: number }>,
  random: () => number = Math.random,
): number | null {
  if (bars.length <= RANDOM_START_CONTEXT_BARS) return null;
  const eligible = bars.slice(RANDOM_START_CONTEXT_BARS);
  const index = Math.min(eligible.length - 1, Math.floor(random() * eligible.length));
  return eligible[index]?.time ?? null;
}

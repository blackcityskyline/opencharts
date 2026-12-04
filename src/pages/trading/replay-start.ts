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

/** Uniform pick over the loaded bars, for "random bar". */
export function randomBarTime(
  bars: ReadonlyArray<{ time: number }>,
  random: () => number = Math.random,
): number | null {
  if (bars.length === 0) return null;
  const index = Math.min(bars.length - 1, Math.floor(random() * bars.length));
  return bars[index]?.time ?? null;
}

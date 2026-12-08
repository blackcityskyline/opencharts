import { TickMarkType } from "lightweight-charts";

/** A label the time axis draws at `time` (UTC seconds). */
export interface TimeAxisMark {
  time: number;
  label: string;
}

/** Smallest gap between two labels before the selector drops marks. */
export const MIN_MARK_SPACING_PX = 52;

/**
 * Labels every `stepMinutes` between `fromSec` and `toSec`.
 *
 * Ticks are anchored to whole UTC hours, so 5/15/30/60-minute steps land on
 * round clock times. When the zoom would crowd the labels, every n-th mark is
 * dropped (keeping a regular spacing) instead of letting them overlap.
 */
export function selectTimeAxisMarks(
  fromSec: number,
  toSec: number,
  widthPx: number,
  stepMinutes: number,
  minSpacingPx = MIN_MARK_SPACING_PX,
  timeZone = "UTC",
): TimeAxisMark[] {
  if (!(stepMinutes > 0) || !(toSec > fromSec) || !(widthPx > 0)) return [];
  const step = Math.round(stepMinutes * 60);
  if (step <= 0) return [];
  const first = Math.ceil(fromSec / step) * step;
  const count = Math.floor((toSec - first) / step) + 1;
  if (count <= 0) return [];

  const pxPerSecond = widthPx / (toSec - fromSec);
  const stride = Math.max(1, Math.ceil(minSpacingPx / (step * pxPerSecond)));

  const marks: TimeAxisMark[] = [];
  for (let i = 0; i < count; i += stride) {
    const time = first + i * step;
    marks.push({ time, label: formatTimeAxisMark(time, step, timeZone) });
  }
  return marks;
}

/**
 * `HH:MM` (or `HH:MM:SS` below a minute) in the chart's timezone, like the
 * library's labels.
 */
export function formatTimeAxisMark(time: number, stepSec: number, timeZone = "UTC"): string {
  const options: Intl.DateTimeFormatOptions = {
    timeZone,
    hourCycle: "h23",
    hour: "2-digit",
    minute: "2-digit",
  };
  if (stepSec < 60) options.second = "2-digit";
  return new Intl.DateTimeFormat("en-GB", options).format(new Date(time * 1000));
}

/**
 * The library's label for an automatic tick, reproduced so a custom step can
 * replace the axis without changing how dates look when the step is "auto".
 */
export function defaultTimeAxisLabel(
  time: number,
  type: TickMarkType,
  timeZone = "UTC",
): string {
  const options: Intl.DateTimeFormatOptions = { timeZone };
  switch (type) {
    case TickMarkType.Year:
      options.year = "numeric";
      break;
    case TickMarkType.Month:
      options.month = "short";
      break;
    case TickMarkType.DayOfMonth:
      options.day = "numeric";
      break;
    case TickMarkType.Time:
      options.hour12 = false;
      options.hour = "2-digit";
      options.minute = "2-digit";
      break;
    case TickMarkType.TimeWithSeconds:
      options.hour12 = false;
      options.hour = "2-digit";
      options.minute = "2-digit";
      options.second = "2-digit";
      break;
  }
  return new Intl.DateTimeFormat(undefined, options).format(new Date(time * 1000));
}

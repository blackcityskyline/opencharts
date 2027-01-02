import type { Time } from "lightweight-charts";
import { toLocalDateString } from "../../lib/utils.ts";
import { zonedWallTimeToUtcMs } from "../../lib/sessions.ts";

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

/** 81.2: a replay starts with at least this many bars to the left of the cursor. */
export const MIN_REPLAY_HISTORY_BARS = 300;
/** Bars fetched before the session day as chart context (a small margin over the floor). */
export const REPLAY_HISTORY_FETCH_BARS = 360;

export type SessionPresetId = "frankfurt" | "london" | "newyork" | "nyse";
export type ReplaySessionStart = SessionPresetId | "custom";

export const SESSION_OPEN_PRESETS: ReadonlyArray<{
  id: SessionPresetId;
  label: string;
  tz: string;
  hour: number;
  minute: number;
}> = [
  { id: "frankfurt", label: "Frankfurt open", tz: "Europe/Berlin", hour: 8, minute: 0 },
  { id: "london", label: "London open", tz: "Europe/London", hour: 8, minute: 0 },
  { id: "newyork", label: "New York open", tz: "America/New_York", hour: 8, minute: 0 },
  { id: "nyse", label: "NYSE open", tz: "America/New_York", hour: 9, minute: 30 },
];

export type RandomDayRange = "3m" | "1y" | "loaded";

export interface RandomDaySettings {
  start: ReplaySessionStart;
  /** HH:MM in the app zone; used when `start` is "custom". */
  customHour: string;
  range: RandomDayRange;
  weekdaysOnly: boolean;
}

export const DEFAULT_RANDOM_DAY_SETTINGS: RandomDaySettings = {
  start: "london",
  customHour: "08:00",
  range: "3m",
  weekdaysOnly: true,
};

function parseHour(value: string): { hour: number; minute: number } | null {
  const match = /^(\d{1,2}):(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  if (!Number.isInteger(hour) || hour < 0 || hour > 23) return null;
  if (!Number.isInteger(minute) || minute < 0 || minute > 59) return null;
  return { hour, minute };
}

/** The chosen session open on `date` as epoch milliseconds. */
export function sessionOpenMs(
  date: string,
  start: ReplaySessionStart,
  customHour = "08:00",
): number {
  if (start === "custom") {
    const time = parseHour(customHour) ?? { hour: 8, minute: 0 };
    const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
    return new Date(year, month - 1, day, time.hour, time.minute, 0, 0).getTime();
  }
  const preset = SESSION_OPEN_PRESETS.find((entry) => entry.id === start) ?? SESSION_OPEN_PRESETS[1]!;
  return zonedWallTimeToUtcMs(preset.tz, date, preset.hour, preset.minute);
}

function addDateDays(date: string, days: number): string {
  const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
  return new Date(Date.UTC(year, month - 1, day + days)).toISOString().slice(0, 10);
}

function utcDay(date: string): number {
  const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
  return new Date(Date.UTC(year, month - 1, day)).getUTCDay();
}

function isWeekend(date: string): boolean {
  const day = utcDay(date);
  return day === 0 || day === 6;
}

/** Next/previous weekday (the provider's closed days are reported when replay starts). */
export function shiftTradingDate(date: string, direction: -1 | 1): string {
  let next = addDateDays(date, direction);
  for (let guard = 0; guard < 7 && isWeekend(next); guard += 1) {
    next = addDateDays(next, direction);
  }
  return next;
}

export function dateBoundsForRange(
  range: RandomDayRange,
  endDate: string,
  historyStartDate?: string,
): { from: string; to: string } {
  if (range === "loaded" && historyStartDate) {
    return { from: historyStartDate <= endDate ? historyStartDate : endDate, to: endDate };
  }
  const days = range === "1y" ? 365 : 90;
  return { from: addDateDays(endDate, -days), to: endDate };
}

/** A deterministic random day (the `random` source is injectable for tests). */
export function pickRandomDay(
  settings: RandomDaySettings,
  bounds: { from: string; to: string },
  random: () => number = Math.random,
): { date: string; timestampMs: number } | null {
  const days: string[] = [];
  let date = bounds.from;
  let guard = 0;
  while (date <= bounds.to && guard < 4000) {
    if (!settings.weekdaysOnly || !isWeekend(date)) days.push(date);
    date = addDateDays(date, 1);
    guard += 1;
  }
  if (days.length === 0) return null;
  const index = Math.min(days.length - 1, Math.max(0, Math.floor(random() * days.length)));
  const picked = days[index]!;
  return {
    date: picked,
    timestampMs: sessionOpenMs(picked, settings.start, settings.customHour),
  };
}

/** Seeded PRNG for deterministic tests (mulberry32). */
export function seededRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

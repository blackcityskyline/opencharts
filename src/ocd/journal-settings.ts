/**
 * `oc_journal_settings` (docs/ROADMAP.md → 42.9, 42.9a).
 *
 * The same key and shape the server reads, so the settings UI and the capture
 * orchestrator cannot drift. Validation mirrors `oc_core::journal_settings`:
 * one to six timeframes, no duplicates, `entry`/`exit`, 1..10000 bars.
 */

import { userData } from "../lib/user-data.ts";

export const JOURNAL_SETTINGS_KEY = "oc_journal_settings";
export const MAX_TIMEFRAMES = 6;

export interface JournalSettings {
  autoShots: boolean;
  tfs: string[];
  events: string[];
  window: number;
  timezone: string;
}

export const DEFAULT_JOURNAL_SETTINGS: JournalSettings = {
  autoShots: false,
  tfs: ["M5", "M15", "H1"],
  events: ["entry"],
  window: 120,
  timezone: "local",
};

/**
 * One timeframe as the server parses it. A bare number means minutes (`5` →
 * `5m`); `M5`/`H1`/`D1` keep their prefix form; a suffix is case-insensitive.
 * Returns `null` for anything else.
 */
export function normalizeTimeframe(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  // `M5`/`H1`/`D1` and `5m`/`1h`/`1d` are one interval; store the suffix form
  // so duplicate detection cannot miss a spelling.
  if (/^[MHD]\d+$/.test(trimmed)) {
    const step = Number(trimmed.slice(1));
    if (!(step > 0)) return null;
    const unit = trimmed[0] === "M" ? "m" : trimmed[0] === "H" ? "h" : "d";
    return `${step}${unit}`;
  }
  const withUnit = /^\d+$/.test(trimmed) ? `${trimmed}m` : trimmed;
  const lower = withUnit.toLowerCase();
  const match = /^(\d+)([smhdw])$/.exec(lower);
  if (!match || Number(match[1]) < 1) return null;
  return lower;
}

/** Why a row cannot be saved, or `null`. Duplicates compare normalised forms. */
export function timeframeProblem(
  text: string,
  all: readonly string[],
  index: number,
): string | null {
  if (!text.trim()) return "required";
  const tf = normalizeTimeframe(text);
  if (!tf) return "not a timeframe";
  const key = tf.toLowerCase();
  const duplicate = all.some(
    (other, otherIndex) =>
      otherIndex !== index && normalizeTimeframe(other)?.toLowerCase() === key,
  );
  return duplicate ? "duplicate" : null;
}

/** Stored value merged over the defaults; a broken list falls back whole. */
export function readJournalSettings(): JournalSettings {
  const raw = userData.getJSON<unknown>(JOURNAL_SETTINGS_KEY, null);
  if (raw == null || typeof raw !== "object") return { ...DEFAULT_JOURNAL_SETTINGS };
  const value = raw as Record<string, unknown>;
  const tfs = Array.isArray(value.tfs)
    ? value.tfs.filter((tf): tf is string => typeof tf === "string")
    : [];
  return {
    autoShots:
      typeof value.autoShots === "boolean" ? value.autoShots : DEFAULT_JOURNAL_SETTINGS.autoShots,
    tfs: tfs.length > 0 ? tfs : [...DEFAULT_JOURNAL_SETTINGS.tfs],
    events:
      Array.isArray(value.events) &&
      value.events.every((event): event is string => event === "entry" || event === "exit")
        ? value.events
        : [...DEFAULT_JOURNAL_SETTINGS.events],
    window:
      typeof value.window === "number" && value.window >= 1 && value.window <= 10_000
        ? value.window
        : DEFAULT_JOURNAL_SETTINGS.window,
    timezone:
      typeof value.timezone === "string" && value.timezone.trim()
        ? value.timezone
        : DEFAULT_JOURNAL_SETTINGS.timezone,
  };
}

export function saveJournalSettings(settings: JournalSettings): void {
  userData.setJSON(JOURNAL_SETTINGS_KEY, settings);
}

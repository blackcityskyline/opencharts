/**
 * Liveness settings (docs/ROADMAP.md → 53.5): the dead-man's-switch URL and
 * how long a silent source waits before the owner is told.
 *
 * Stored as the `oc_watch` kv row, which `ocd`'s own monitor reads every few
 * seconds; the screen never talks to the heartbeat endpoint itself.
 */

import { ocdBaseUrl } from "./alerts.ts";

export const WATCH_KEY = "oc_watch";
export const DEFAULT_TIMEOUT_SECONDS = 120;
export const DEFAULT_CONVERSION_TTL_SECONDS = 120;

export interface WatchSettings {
  heartbeatUrl: string;
  sourceTimeoutSeconds: number;
  conversionTtlSeconds: number;
}

export function parseWatch(value: string | null): WatchSettings {
  let parsed: Partial<WatchSettings> = {};
  try {
    parsed = value ? (JSON.parse(value) as Partial<WatchSettings>) : {};
  } catch {
    parsed = {};
  }
  const positive = (value: unknown, fallback: number): number =>
    typeof value === "number" && Number.isSafeInteger(value) && value > 0
      ? value
      : fallback;
  return {
    heartbeatUrl: typeof parsed.heartbeatUrl === "string" ? parsed.heartbeatUrl : "",
    sourceTimeoutSeconds: positive(parsed.sourceTimeoutSeconds, DEFAULT_TIMEOUT_SECONDS),
    conversionTtlSeconds: positive(
      parsed.conversionTtlSeconds,
      DEFAULT_CONVERSION_TTL_SECONDS,
    ),
  };
}

async function currentRev(baseUrl: string): Promise<number | null> {
  const response = await fetch(`${baseUrl}/api/kv/${WATCH_KEY}`, { credentials: "include" });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`ocd: watch → ${response.status}`);
  return ((await response.json()) as { rev: number }).rev;
}

export async function fetchWatch(baseUrl = ocdBaseUrl()): Promise<WatchSettings> {
  const response = await fetch(`${baseUrl}/api/kv/${WATCH_KEY}`, { credentials: "include" });
  if (response.status === 404) return parseWatch(null);
  if (!response.ok) throw new Error(`ocd: watch → ${response.status}`);
  return parseWatch(((await response.json()) as { value: string }).value);
}

export async function saveWatch(
  settings: WatchSettings,
  baseUrl = ocdBaseUrl(),
): Promise<void> {
  const response = await fetch(`${baseUrl}/api/kv/${WATCH_KEY}`, {
    method: "PUT",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ value: JSON.stringify(settings), baseRev: await currentRev(baseUrl) }),
  });
  if (!response.ok) throw new Error(`ocd: watch → ${response.status}`);
}

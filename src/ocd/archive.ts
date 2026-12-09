/**
 * Archive coverage for Settings → Data (docs/ROADMAP.md → 38.5, 40.1).
 *
 * Read-only: opening a chart never starts a backfill. The server starts one on
 * its own start, when the set changes (`PUT /api/archive/symbols`) and on an
 * explicit `POST /api/archive/backfill`; this only shows what it is doing.
 */

import { ocdBaseUrl } from "./alerts.ts";

export type ArchiveReason = "start" | "set" | "manual" | "repair";

export interface ArchiveSymbol {
  symbol: string;
  /** How far back the set asks this symbol to reach. */
  days: number;
  from: number | null;
  to: number | null;
  gaps: number;
  rows: number;
  /** Why a job is queued or running; `null` when idle. */
  reason: ArchiveReason | null;
  running: boolean;
  /** Stored minutes compared with the venue by the last integrity check. */
  checked: number;
  /** How many of those disagreed; a mismatch refetches its hour. */
  mismatches: number;
  /** UTC seconds of the last check, `null` until the first one. */
  lastCheck: number | null;
}

export interface ArchiveStatus {
  dbBytes: number;
  symbols: ArchiveSymbol[];
}

export async function fetchArchiveStatus(baseUrl = ocdBaseUrl()): Promise<ArchiveStatus> {
  const response = await fetch(`${baseUrl}/api/archive/status`, { credentials: "include" });
  if (!response.ok) throw new Error(`ocd: archive → ${response.status}`);
  return (await response.json()) as ArchiveStatus;
}

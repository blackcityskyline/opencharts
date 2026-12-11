/**
 * The last-backup line (docs/ROADMAP.md → 53.4).
 *
 * The server names the newest completed snapshot (a directory with a
 * manifest.json) and its age; this file turns that into the one line Settings
 * shows. Three days is the red threshold, and it is the server's own constant
 * so the screen cannot disagree with the API.
 */

import { ocdBaseUrl } from "./alerts.ts";

export interface BackupLast {
  name: string;
  createdAt: string;
  bytes: number;
}

export interface BackupStatus {
  last: BackupLast | null;
  ageSeconds: number | null;
  staleAfterSeconds: number;
  stale: boolean;
}

export const STALE_AFTER_SECONDS = 3 * 24 * 60 * 60;

export async function fetchBackupStatus(baseUrl = ocdBaseUrl()): Promise<BackupStatus> {
  const response = await fetch(`${baseUrl}/api/admin/backup/status`, {
    credentials: "include",
  });
  if (!response.ok) throw new Error(`ocd: backup → ${response.status}`);
  return (await response.json()) as BackupStatus;
}

/** The line itself, and whether it is red. */
export function backupSummary(status: BackupStatus): { text: string; stale: boolean } {
  if (!status.last || status.ageSeconds === null) {
    return { text: "No backup yet", stale: true };
  }
  const size = `${(status.last.bytes / 1024 / 1024).toFixed(1)} MB`;
  if (status.stale) {
    const days = Math.floor(status.ageSeconds / 86_400);
    return {
      text: `No backup for ${days} day${days === 1 ? "" : "s"} · last ${size}`,
      stale: true,
    };
  }
  const hours = Math.floor(status.ageSeconds / 3_600);
  const age =
    hours < 1 ? "less than an hour ago" : hours < 48 ? `${hours} h ago` : `${Math.floor(hours / 24)} d ago`;
  return { text: `Last backup ${age} · ${size}`, stale: false };
}

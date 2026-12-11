/**
 * Settings → Data → Backup (docs/ROADMAP.md → 53.4). Read-only: the timer
 * that runs `ocd-cli backup pull` is the laptop's, not the browser's.
 */

import { useEffect, useState } from "react";

import {
  backupSummary,
  fetchBackupStatus,
  type BackupStatus as Status,
} from "../../ocd/backup.ts";

export function BackupStatus({ baseUrl, intervalMs = 60_000 }: { baseUrl?: string; intervalMs?: number }) {
  const [status, setStatus] = useState<Status | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const load = () => {
      void fetchBackupStatus(baseUrl)
        .then((next) => {
          if (cancelled) return;
          setStatus(next);
          setError(null);
        })
        .catch((problem: unknown) => {
          if (cancelled) return;
          setError(problem instanceof Error ? problem.message : "backup status unavailable");
        });
    };
    load();
    const timer = window.setInterval(load, intervalMs);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [baseUrl, intervalMs]);

  if (error) return <p className="text-xs text-muted-foreground">{error}</p>;
  if (!status) return <p className="text-xs text-muted-foreground">Loading backup…</p>;
  const line = backupSummary(status);
  return (
    <p className={`text-xs ${line.stale ? "text-red-500" : "text-muted-foreground"}`}>{line.text}</p>
  );
}

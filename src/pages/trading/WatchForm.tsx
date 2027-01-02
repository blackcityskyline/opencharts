/**
 * Settings → Notifications → Liveness (docs/ROADMAP.md → 53.5).
 *
 * A dead-man's-switch URL the owner chooses (healthchecks.io or any ping URL;
 * empty is off) and the silence window per source. Saved as the `oc_watch` kv
 * row, so `ocd` picks it up on its next poll without a restart.
 */

import { useEffect, useState } from "react";

import { toast } from "../../services/toast.ts";
import {
  DEFAULT_CONVERSION_TTL_SECONDS,
  DEFAULT_TIMEOUT_SECONDS,
  fetchWatch,
  saveWatch,
  type WatchSettings as Settings,
} from "../../ocd/liveness.ts";

export function WatchForm() {
  const [heartbeatUrl, setHeartbeatUrl] = useState("");
  const [minutes, setMinutes] = useState(String(DEFAULT_TIMEOUT_SECONDS / 60));
  const [conversionTtl, setConversionTtl] = useState(
    String(DEFAULT_CONVERSION_TTL_SECONDS),
  );
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    void fetchWatch()
      .then((settings) => {
        setHeartbeatUrl(settings.heartbeatUrl);
        setMinutes(String(Math.round(settings.sourceTimeoutSeconds / 60)));
        setConversionTtl(String(settings.conversionTtlSeconds));
      })
      .catch(() => toast.error("Liveness settings", "Server unreachable"))
      .finally(() => setLoaded(true));
  }, []);

  const save = () => {
    const parsed = Number(minutes);
    const seconds = Number.isFinite(parsed) && parsed > 0 ? Math.round(parsed * 60) : DEFAULT_TIMEOUT_SECONDS;
    const parsedTtl = Number(conversionTtl);
    const ttl =
      Number.isFinite(parsedTtl) && parsedTtl > 0
        ? Math.round(parsedTtl)
        : DEFAULT_CONVERSION_TTL_SECONDS;
    const settings: Settings = {
      heartbeatUrl: heartbeatUrl.trim(),
      sourceTimeoutSeconds: seconds,
      conversionTtlSeconds: ttl,
    };
    setBusy(true);
    void saveWatch(settings)
      .then(() => toast.success("Liveness saved", heartbeatUrl.trim() ? "Heartbeat every minute" : "Heartbeat off"))
      .catch((error: unknown) =>
        toast.error("Save failed", error instanceof Error ? error.message : "Server unreachable"),
      )
      .finally(() => setBusy(false));
  };

  return (
    <div className="mt-3 border-t border-outline pt-3">
      <label className="block text-[11px] font-medium text-foreground">
        Heartbeat URL
        <input
          type="url"
          value={heartbeatUrl}
          disabled={!loaded || busy}
          onChange={(event) => setHeartbeatUrl(event.target.value)}
          placeholder="https://hc-ping.com/… (empty is off)"
          className="mt-1 w-full rounded-control border border-outline bg-background px-2 py-1 text-[11px] text-foreground"
        />
      </label>
      <p className="mt-1 text-[10px] text-muted-foreground">
        ocd GETs this once a minute, so a dead box is noticed from outside.
      </p>
      <label className="mt-2 block text-[11px] font-medium text-foreground">
        Tell me when a source has not ticked for
        <div className="mt-1 flex items-center gap-1">
          <input
            type="number"
            min={1}
            value={minutes}
            disabled={!loaded || busy}
            onChange={(event) => setMinutes(event.target.value)}
            className="w-16 rounded-control border border-outline bg-background px-2 py-1 text-[11px] text-foreground"
          />
          <span className="text-[10px] text-muted-foreground">minutes</span>
        </div>
      </label>
      <label className="mt-2 block text-[11px] font-medium text-foreground">
        Treat a currency converter quote as fresh for
        <div className="mt-1 flex items-center gap-1">
          <input
            type="number"
            min={1}
            value={conversionTtl}
            disabled={!loaded || busy}
            onChange={(event) => setConversionTtl(event.target.value)}
            className="w-16 rounded-control border border-outline bg-background px-2 py-1 text-[11px] text-foreground"
          />
          <span className="text-[10px] text-muted-foreground">seconds</span>
        </div>
      </label>
      <button
        type="button"
        disabled={!loaded || busy}
        onClick={save}
        className="mt-2 rounded-control border border-outline px-3 py-1.5 text-xs text-foreground hover:bg-muted disabled:opacity-50"
      >
        {busy ? "Saving…" : "Save liveness"}
      </button>
    </div>
  );
}

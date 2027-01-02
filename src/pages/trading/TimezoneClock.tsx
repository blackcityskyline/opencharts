import { useEffect, useState } from "react";
import { Clock } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import {
  clockText,
  clockTime,
  resolveZone,
  searchTimeZones,
  zoneName,
  zoneOffsetLabel,
} from "./chart-timezone.ts";

export interface TimezoneClockProps {
  /** The stored preference: `local`, `utc`, `exchange` or an IANA id. */
  zoneId: string;
  onZoneChange: (id: string) => void;
}

/**
 * The bottom-right clock. It ticks once a second, and a click opens the zone
 * picker: the three pins (local, UTC, exchange) plus a search over every IANA
 * zone the browser knows.
 */
export function TimezoneClock({ zoneId, onZoneChange }: TimezoneClockProps) {
  const [now, setNow] = useState(() => Date.now());
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");

  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, []);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);

  const timeZone = resolveZone(zoneId);
  const label = clockText(now, timeZone);
  const pin = (id: string) => zoneId === id || (id === "local" && !zoneId);

  const choose = (id: string) => {
    onZoneChange(id);
    setOpen(false);
    setQuery("");
  };

  return (
    <div data-chart-clock className="absolute bottom-8 right-[92px] z-30 text-[10px]">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-label={`Chart clock ${label}. Choose timezone`}
        title={label}
        aria-expanded={open}
        className={cn(
          "flex items-center gap-1 rounded-control border border-outline bg-card/80 px-1.5 py-0.5 font-mono tabular-nums text-muted-foreground backdrop-blur-sm hover:text-foreground",
          open && "border-outline text-foreground",
        )}
      >
        <Clock className="icon-xs shrink-0" />
        <span data-clock-time>{clockTime(now, timeZone)}</span>
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-30" onClick={() => setOpen(false)} />
          <div
            role="dialog"
            aria-label="Timezone"
            className="absolute bottom-full right-0 z-40 mb-1 w-64 rounded-control border border-outline bg-card p-1 shadow-xl"
          >
            {(
              [
                ["local", "Local"],
                ["utc", "UTC"],
                ["exchange", "Exchange"],
              ] as const
            ).map(([id, text]) => (
              <button
                key={id}
                type="button"
                onClick={() => choose(id)}
                className={cn(
                  "flex w-full items-center justify-between rounded-control px-2 py-1 text-left hover:bg-secondary",
                  pin(id) && "text-primary",
                )}
              >
                <span>{text}</span>
                <span className="font-mono text-[9px] text-muted-foreground">
                  {zoneOffsetLabel(resolveZone(id), now)}
                </span>
              </button>
            ))}
            <div className="my-1 border-t border-outline" />
            <input
              autoFocus
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search timezone…"
              aria-label="Search timezone"
              className="mb-1 w-full rounded-control border border-outline bg-secondary px-2 py-1 text-[11px] text-foreground placeholder:text-muted-foreground/60"
            />
            <div className="max-h-52 overflow-y-auto">
              {searchTimeZones(query, now).map((zone) => (
                <button
                  key={zone}
                  type="button"
                  onClick={() => choose(zone)}
                  className={cn(
                    "flex w-full items-center justify-between rounded-control px-2 py-1 text-left hover:bg-secondary",
                    resolveZone(zoneId) === zone && "text-primary",
                  )}
                >
                  <span className="truncate">{zoneName(zone)}</span>
                  <span className="shrink-0 font-mono text-[9px] text-muted-foreground">
                    {zoneOffsetLabel(zone, now)}
                  </span>
                </button>
              ))}
            </div>
          </div>
        </>
      )}
    </div>
  );
}

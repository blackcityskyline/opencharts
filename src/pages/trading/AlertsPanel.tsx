import { useEffect, useState } from "react";
import { Pencil, Settings, Trash2 } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import type { AlertRow } from "./alerts-view.ts";

export interface AlertsPanelProps {
  alerts: AlertRow[];
  onEdit: (row: AlertRow) => void;
  onDelete: (row: AlertRow) => void;
  /** Puts a just-deleted alert back; offered for five seconds. */
  onUndo: (row: AlertRow) => void;
  onOpenSettings: () => void;
}

const STATUS_STYLE: Record<AlertRow["status"], string> = {
  active: "text-emerald-400",
  triggered: "text-amber-400",
  paused: "text-muted-foreground",
  error: "text-destructive",
};

function formatWhen(ms: number | null): string {
  if (ms == null) return "—";
  return new Date(ms).toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/**
 * The alerts side panel: one row per armed alert and per fired server alert.
 * Editing and deleting appear on hover and on keyboard focus; a delete can be
 * undone for five seconds without a confirmation step.
 */
export function AlertsPanel({ alerts, onEdit, onDelete, onUndo, onOpenSettings }: AlertsPanelProps) {
  const [pending, setPending] = useState<AlertRow | null>(null);

  useEffect(() => {
    if (!pending) return;
    const timer = setTimeout(() => setPending(null), 5000);
    return () => clearTimeout(timer);
  }, [pending]);

  const remove = (row: AlertRow) => {
    onDelete(row);
    setPending(row);
  };

  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center gap-2 border-b border-outline bg-card px-3 py-2">
        <h3 className="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
          Alerts
        </h3>
        {alerts.length > 0 && (
          <span className="rounded-pill bg-secondary px-1.5 text-[9px] tabular-nums text-muted-foreground">
            {alerts.length}
          </span>
        )}
        <button
          type="button"
          onClick={onOpenSettings}
          aria-label="Alert settings"
          title="Alert settings"
          className="ml-auto rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
        >
          <Settings className="icon-sm" />
        </button>
      </div>

      {pending && (
        <div
          data-alert-undo
          className="flex items-center justify-between gap-2 border-b border-outline bg-secondary/60 px-3 py-1 text-[10px] text-muted-foreground"
        >
          <span className="truncate">Deleted {pending.symbol} alert</span>
          <button
            type="button"
            onClick={() => {
              onUndo(pending);
              setPending(null);
            }}
            className="shrink-0 font-semibold text-primary hover:underline"
          >
            Undo
          </button>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto">
        {alerts.length === 0 ? (
          <p className="px-3 py-8 text-center text-xs text-muted-foreground">
            No alerts yet. Add one from an indicator's legend.
          </p>
        ) : (
          alerts.map((row) => (
            <div
              key={row.id}
              data-alert-row={row.id}
              className="group flex items-center gap-2 border-b border-outline px-3 py-1.5 text-xs hover:bg-secondary focus-within:bg-secondary"
            >
              <span
                aria-label={`Status ${row.status}`}
                title={row.status}
                className={cn("h-1.5 w-1.5 shrink-0 rounded-pill bg-current", STATUS_STYLE[row.status])}
              />
              <div className="min-w-0 flex-1">
                <div className="flex items-baseline gap-1.5">
                  <span className="truncate font-semibold">{row.symbol}</span>
                  <span className="truncate text-[10px] text-muted-foreground">
                    {row.condition}
                    {row.interval ? ` · ${row.interval}` : ""}
                  </span>
                </div>
                <div className="flex gap-2 text-[10px] text-muted-foreground/80">
                  <span title="Created">c {formatWhen(row.createdAt)}</span>
                  <span title="Last fired">f {formatWhen(row.lastFiredAt)}</span>
                </div>
              </div>
              <div className="flex shrink-0 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
                {row.instanceUid && (
                  <button
                    type="button"
                    onClick={() => onEdit(row)}
                    aria-label={`Edit ${row.symbol} ${row.condition} alert`}
                    title="Edit alert"
                    className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    <Pencil className="icon-xs" />
                  </button>
                )}
                {row.instanceUid && (
                  <button
                    type="button"
                    onClick={() => remove(row)}
                    aria-label={`Delete ${row.symbol} ${row.condition} alert`}
                    title="Delete alert"
                    className="rounded-control p-1 text-muted-foreground hover:bg-destructive/20 hover:text-destructive"
                  >
                    <Trash2 className="icon-xs" />
                  </button>
                )}
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}

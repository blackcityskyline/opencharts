import { useRef, useState } from "react";
import { LayoutGrid, X } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import type { ChartLayout } from "./chart-layouts.ts";

export interface WorkspaceTabsProps {
  layouts: readonly ChartLayout[];
  active: string;
  onActivate: (name: string) => void;
  onClose: (name: string) => void;
  onRename: (from: string, to: string) => void;
  onReorder: (from: number, to: number) => void;
}

/** 80.3: row-1 workspace tabs, one per saved layout. */
export function WorkspaceTabs({
  layouts,
  active,
  onActivate,
  onClose,
  onRename,
  onReorder,
}: WorkspaceTabsProps) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const dragFrom = useRef<number | null>(null);

  const commit = (from: string) => {
    const name = draft.trim();
    setEditing(null);
    if (name && name !== from) onRename(from, name);
  };

  return (
    <div role="tablist" aria-label="Workspace tabs" className="flex min-w-0 items-center gap-1">
      {layouts.map((layout, index) => {
        const selected = layout.name === active;
        return (
          <div
            key={layout.name}
            role="tab"
            aria-label={layout.name}
            aria-selected={selected}
            tabIndex={selected ? 0 : -1}
            draggable={editing !== layout.name}
            onDragStart={(event) => {
              dragFrom.current = index;
              event.dataTransfer?.setData("text/plain", String(index));
              if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
            }}
            onDragOver={(event) => {
              event.preventDefault();
              if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
            }}
            onDrop={(event) => {
              event.preventDefault();
              const raw = event.dataTransfer?.getData("text/plain");
              const from = raw !== "" && raw != null ? Number(raw) : dragFrom.current;
              dragFrom.current = null;
              if (from != null && Number.isInteger(from) && from !== index) {
                onReorder(from, index);
              }
            }}
            onClick={() => onActivate(layout.name)}
            onDoubleClick={(event) => {
              event.stopPropagation();
              setEditing(layout.name);
              setDraft(layout.name);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                onActivate(layout.name);
              }
            }}
            className={cn(
              "group flex h-7 min-w-0 max-w-[160px] cursor-pointer items-center gap-1 rounded-control border px-2 text-xs transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary",
              selected
                ? "border-outline bg-primary/15 text-foreground"
                : "border-transparent text-muted-foreground hover:bg-secondary hover:text-foreground",
            )}
          >
            <LayoutGrid className="icon-sm shrink-0" aria-hidden="true" />
            {editing === layout.name ? (
              <input
                autoFocus
                aria-label="Rename workspace tab"
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                onBlur={() => commit(layout.name)}
                onKeyDown={(event) => {
                  event.stopPropagation();
                  if (event.key === "Enter") {
                    event.preventDefault();
                    commit(layout.name);
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    setEditing(null);
                  }
                }}
                onClick={(event) => event.stopPropagation()}
                className="min-w-0 flex-1 rounded-control border border-outline px-1 py-0 text-xs"
              />
            ) : (
              <span className="min-w-0 flex-1 truncate">{layout.name}</span>
            )}
            <button
              type="button"
              aria-label={`Close ${layout.name}`}
              title={`Close ${layout.name}`}
              onClick={(event) => {
                event.stopPropagation();
                onClose(layout.name);
              }}
              className="rounded-control p-0.5 text-muted-foreground opacity-70 hover:bg-background hover:text-foreground group-hover:opacity-100"
            >
              <X className="icon-xs" aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}

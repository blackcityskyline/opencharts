/* eslint-disable react-refresh/only-export-components */
import { useCallback, useEffect, useRef, useState } from "react";
import { BookOpen, CandlestickChart, ChevronDown, FlaskConical, type LucideIcon } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { useAuthStore } from "../../services/store.tsx";

export type WorkspaceMode = "trading" | "lab" | "journal";

const MODE_PREF = "workspace_mode";

const MODES: Array<{
  id: WorkspaceMode;
  label: string;
  key: string;
  shortcut: string;
  icon: LucideIcon;
}> = [
  { id: "trading", label: "Trading", key: "1", shortcut: "Alt+1", icon: CandlestickChart },
  { id: "lab", label: "Lab", key: "2", shortcut: "Alt+2", icon: FlaskConical },
  { id: "journal", label: "Journal", key: "3", shortcut: "Alt+3", icon: BookOpen },
];

function isMode(value: unknown): value is WorkspaceMode {
  return MODES.some((mode) => mode.id === value);
}

function modeFromHash(): WorkspaceMode | null {
  if (typeof window === "undefined") return null;
  const fragment = window.location.hash.replace(/^#\/?/, "").split(/[/?]/)[0] ?? "";
  let raw = fragment;
  try {
    raw = decodeURIComponent(fragment);
  } catch {
    return null;
  }
  raw = raw.trim().toLowerCase();
  return isMode(raw) ? raw : null;
}

/** The active workspace mode: URL hash first, last mode for this viewer second. */
export function useWorkspaceMode(): {
  mode: WorkspaceMode;
  setMode: (next: WorkspaceMode) => void;
} {
  const userId = useAuthStore((s) => s.user?.id);
  const [mode, setModeState] = useState<WorkspaceMode>(() => {
    const fromHash = modeFromHash();
    if (fromHash) return fromHash;
    const saved = readTraderPrefs(userId)[MODE_PREF];
    return isMode(saved) ? saved : "trading";
  });

  const setMode = useCallback(
    (next: WorkspaceMode) => {
      if (!isMode(next)) return;
      setModeState(next);
      const prefs = readTraderPrefs(userId);
      if (prefs[MODE_PREF] !== next) {
        writeTraderPrefs({ ...prefs, [MODE_PREF]: next }, userId);
      }
      if (typeof window !== "undefined" && window.location.hash !== `#${next}`) {
        window.location.hash = next;
      }
    },
    [userId],
  );

  useEffect(() => {
    const onHash = () => {
      const fromHash = modeFromHash();
      const saved = readTraderPrefs(userId)[MODE_PREF];
      const next = fromHash ?? (isMode(saved) ? saved : "trading");
      if (!fromHash) {
        window.history.replaceState(
          null,
          "",
          `${window.location.pathname}${window.location.search}#${next}`,
        );
      }
      setModeState(next);
      const prefs = readTraderPrefs(userId);
      if (prefs[MODE_PREF] !== next) {
        writeTraderPrefs({ ...prefs, [MODE_PREF]: next }, userId);
      }
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, [userId]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (
        event.repeat ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey ||
        !event.altKey ||
        event.defaultPrevented ||
        event.isComposing
      ) {
        return;
      }
      const digit =
        event.code === "Digit1"
          ? "1"
          : event.code === "Digit2"
            ? "2"
            : event.code === "Digit3"
              ? "3"
              : event.key;
      const hit = MODES.find((item) => item.key === digit);
      if (!hit) return;
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable ||
          target.closest('[role="dialog"]') !== null)
      ) {
        return;
      }
      if (document.querySelector('[role="dialog"]')) return;
      event.preventDefault();
      setMode(hit.id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [setMode]);

  useEffect(() => {
    const fromHash = modeFromHash();
    if ((fromHash == null && mode !== "trading") || (window.location.hash && fromHash == null)) {
      window.history.replaceState(
        null,
        "",
        `${window.location.pathname}${window.location.search}#${mode}`,
      );
    }
    // Restore once for the opening view; later switches write the hash themselves.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return { mode, setMode };
}

function ModeMenu({
  mode,
  setMode,
}: {
  mode: WorkspaceMode;
  setMode: (next: WorkspaceMode) => void;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const current = MODES.find((item) => item.id === mode) ?? MODES[0]!;
  const CurrentIcon = current.icon;

  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) triggerRef.current?.focus();
  };

  useEffect(() => {
    if (!open) return;
    const items = () =>
      Array.from(menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
    items()[0]?.focus();
    const onPointer = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) close();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close(true);
      }
    };
    document.addEventListener("mousedown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const move = (event: React.KeyboardEvent, direction: 1 | -1 | "first" | "last") => {
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [],
    );
    if (items.length === 0) return;
    event.preventDefault();
    const active = items.indexOf(document.activeElement as HTMLElement);
    let next = 0;
    if (direction === "first") next = 0;
    else if (direction === "last") next = items.length - 1;
    else if (direction === 1) next = active < 0 ? 0 : (active + 1) % items.length;
    else next = active <= 0 ? items.length - 1 : active - 1;
    items[next]?.focus();
  };

  return (
    <div ref={rootRef} className="relative shrink-0">
      <button
        ref={triggerRef}
        type="button"
        aria-label={`Mode: ${current.label}`}
        title="Workspace mode"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-keyshortcuts={current.shortcut}
        onClick={() => (open ? close() : setOpen(true))}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            if (open) move(event, event.key === "ArrowDown" ? "first" : "last");
            else setOpen(true);
          }
        }}
        className={cn(
          "flex min-h-7 shrink-0 items-center gap-1 rounded-control px-2 py-1 text-xs font-medium transition-colors",
          open
            ? "bg-secondary text-foreground"
            : "text-muted-foreground hover:bg-secondary/80 hover:text-foreground",
        )}
      >
        <CurrentIcon className="icon-sm" aria-hidden="true" />
        <span>{current.label}</span>
        <ChevronDown className={cn("icon-xs transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <div
          ref={menuRef}
          role="menu"
          aria-label="Mode"
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") move(event, 1);
            else if (event.key === "ArrowUp") move(event, -1);
            else if (event.key === "Home") move(event, "first");
            else if (event.key === "End") move(event, "last");
            else if (event.key === "Enter" || event.key === " ") {
              const active = document.activeElement as HTMLElement | null;
              if (active && menuRef.current?.contains(active) && active.tagName === "BUTTON") {
                event.preventDefault();
                active.click();
              }
            }
          }}
          className="absolute left-0 top-full z-[90] mt-1 min-w-44 overflow-y-auto rounded-panel border border-outline bg-card py-1 text-xs shadow-2xl"
        >
          {MODES.map(({ id, label, shortcut, icon: Icon }) => (
            <button
              key={id}
              type="button"
              role="menuitem"
              aria-label={label}
              aria-current={mode === id ? "page" : undefined}
              onClick={() => {
                setMode(id);
                close(true);
              }}
              className={cn(
                "flex w-full items-center gap-2 px-3 py-1.5 text-left text-foreground hover:bg-secondary",
                mode === id && "bg-primary/15 text-primary",
              )}
            >
              <Icon className="icon-sm shrink-0" aria-hidden="true" />
              <span className="flex-1">{label}</span>
              <span className="text-[10px] tabular-nums text-muted-foreground/70">{shortcut}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** Top-bar mode button with a dropdown of exactly Trading, Lab and Journal. */
export function ModeSwitcher({
  mode,
  onChange,
}: {
  mode?: WorkspaceMode;
  onChange?: (next: WorkspaceMode) => void;
} = {}) {
  if (mode && onChange) return <ModeMenu mode={mode} setMode={onChange} />;
  return <ConnectedModeSwitcher />;
}

function ConnectedModeSwitcher() {
  const { mode, setMode } = useWorkspaceMode();
  return <ModeMenu mode={mode} setMode={setMode} />;
}

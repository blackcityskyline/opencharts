/* eslint-disable react-refresh/only-export-components */
import { useCallback, useEffect, useState } from "react";
import { BookOpen, CandlestickChart, FlaskConical, Settings, type LucideIcon } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { useAuthStore } from "../../services/store.tsx";

export type WorkspaceMode = "trading" | "lab" | "journal" | "settings";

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
  { id: "settings", label: "Settings", key: "4", shortcut: "Alt+4", icon: Settings },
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
      const digit = event.code === "Digit1" ? "1" : event.code === "Digit2" ? "2" : event.code === "Digit3" ? "3" : event.code === "Digit4" ? "4" : event.key;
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

function ModeButtons({
  mode,
  setMode,
}: {
  mode: WorkspaceMode;
  setMode: (next: WorkspaceMode) => void;
}) {
  return (
    <nav
      aria-label="Workspace modes"
      className="flex shrink-0 items-center gap-0.5 rounded-md border border-border/60 bg-background/40 p-0.5"
    >
      {MODES.map(({ id, label, shortcut, icon: Icon }) => (
        <button
          key={id}
          type="button"
          aria-current={mode === id ? "page" : undefined}
          aria-keyshortcuts={shortcut}
          title={`${label} (${shortcut})`}
          onClick={() => setMode(id)}
          className={cn(
            "flex items-center gap-1 rounded px-2 py-1 text-xs font-medium transition-colors",
            mode === id
              ? "bg-primary text-primary-foreground"
              : "text-muted-foreground hover:bg-secondary hover:text-foreground",
          )}
        >
          <Icon className="h-3.5 w-3.5" aria-hidden="true" />
          {label}
        </button>
      ))}
    </nav>
  );
}

/** Top-bar mode switcher; controlled when the parent owns the mode hook. */
export function ModeSwitcher({
  mode,
  onChange,
}: {
  mode?: WorkspaceMode;
  onChange?: (next: WorkspaceMode) => void;
} = {}) {
  if (mode && onChange) return <ModeButtons mode={mode} setMode={onChange} />;
  return <ConnectedModeSwitcher />;
}

function ConnectedModeSwitcher() {
  const { mode, setMode } = useWorkspaceMode();
  return <ModeButtons mode={mode} setMode={setMode} />;
}

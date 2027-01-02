import {
  ChevronDown,
  Clock,
  Code2,
  Database,
  KeyRound,
  Keyboard,
  Layers,
  LayoutGrid,
  LogOut,
  Plus,
  Search,
  Settings,
  User,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "../../lib/utils.ts";
import { CHART_THEMES } from "./constants.ts";
import { useChartPreferences, updateChartPreferences } from "../../hooks/useChartPreferences.ts";
import {
  appModeFromStorage,
  setAppMode,
  type AppMode,
} from "../../hooks/useAppearance.ts";
import { useAuthStore } from "../../services/store.tsx";
import { clearSessionLocalState } from "../../ocd/session.ts";
import { refreshAuth, useOcdAuth } from "../../ocd/auth.ts";
import { TradingLockControl } from "../../ocd/TradingLockControl.tsx";
import { OPEN_HOTKEYS } from "../../components/HotkeyEditor.tsx";
import type { SettingsSection } from "./SettingsHub.tsx";

type MenuEntry = {
  label: string;
  section: SettingsSection;
  icon: typeof User;
};

const MENU_ENTRIES: MenuEntry[] = [
  { label: "Account settings", section: "account", icon: Settings },
  { label: "Trading accounts", section: "accounts", icon: Layers },
  { label: "Data sources", section: "sources", icon: Database },
  { label: "Connections and tokens", section: "tokens", icon: KeyRound },
  { label: "Scripts and agent requests", section: "scripts", icon: Code2 },
];

function sessionLabel(auth: ReturnType<typeof useOcdAuth>): string {
  if (auth === "session") return "Password session";
  if (auth === "network") return "Open network";
  if (auth === "token") return "Token session";
  return "Signed in";
}

function menuItemsOf(panel: HTMLElement | null): HTMLElement[] {
  if (!panel) return [];
  return Array.from(
    panel.querySelectorAll<HTMLElement>(
      'button:not([disabled]), [role="menuitem"]:not([disabled])',
    ),
  ).filter((item, index, all) => all.indexOf(item) === index);
}

interface DropdownShellProps {
  label: string;
  menuLabel: string;
  trigger: ReactNode;
  children: (close: () => void) => ReactNode;
  align?: "left" | "right";
  triggerClassName?: string;
  menuClassName?: string;
}

/** Shared keyboard-operable dropdown shell for row 1 menus. */
function DropdownShell({
  label,
  menuLabel,
  trigger,
  children,
  align = "left",
  triggerClassName,
  menuClassName,
}: DropdownShellProps) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const focusOnOpen = useRef(false);
  const close = (refocus = false) => {
    setOpen(false);
    if (refocus) triggerRef.current?.focus();
  };
  useEffect(() => {
    if (!open) return;
    if (focusOnOpen.current) {
      focusOnOpen.current = false;
      menuItemsOf(panelRef.current)[0]?.focus();
    }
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
    const items = menuItemsOf(panelRef.current);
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
  const openWith = (focusFirst: boolean) => {
    focusOnOpen.current = focusFirst;
    setOpen(true);
  };
  return (
    <div ref={rootRef} className="relative shrink-0">
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => (open ? close() : openWith(false))}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown") {
            event.preventDefault();
            if (open) move(event, "first");
            else openWith(true);
          } else if (event.key === "ArrowUp") {
            event.preventDefault();
            if (open) move(event, "last");
            else openWith(true);
          }
        }}
        className={cn(
          "flex min-h-7 items-center gap-1 rounded-control px-2 py-1 text-xs font-medium transition-colors",
          open
            ? "bg-secondary text-foreground"
            : "text-muted-foreground hover:bg-secondary/80 hover:text-foreground",
          triggerClassName,
        )}
      >
        {trigger}
      </button>
      {open && (
        <div
          ref={panelRef}
          role="menu"
          aria-label={menuLabel}
          onKeyDown={(event) => {
            const target = event.target as HTMLElement | null;
            if (target && ["SELECT", "INPUT", "TEXTAREA"].includes(target.tagName)) return;
            if (event.key === "ArrowDown") move(event, 1);
            else if (event.key === "ArrowUp") move(event, -1);
            else if (event.key === "Home") move(event, "first");
            else if (event.key === "End") move(event, "last");
            else if (event.key === "Enter" || event.key === " ") {
              const active = document.activeElement as HTMLElement | null;
              if (active && panelRef.current?.contains(active) && active.tagName === "BUTTON") {
                event.preventDefault();
                active.click();
              }
            }
          }}
          className={cn(
            "absolute top-full z-[90] mt-1 max-h-[75vh] min-w-56 overflow-y-auto rounded-panel border border-outline bg-card py-1 text-xs shadow-2xl",
            align === "right" ? "right-0" : "left-0",
            menuClassName,
          )}
        >
          {/* eslint-disable-next-line react-hooks/refs */}
          {children(() => close(true))}
        </div>
      )}
    </div>
  );
}

function AccountMenu({
  onOpenSettings,
  onSignOut,
}: {
  onOpenSettings?: (section: SettingsSection) => void;
  onSignOut?: () => void;
}) {
  const user = useAuthStore((s) => s.user);
  const auth = useOcdAuth();
  const { themeId } = useChartPreferences();
  const [mode, setModeState] = useState<AppMode>(() => appModeFromStorage());
  const [busy, setBusy] = useState(false);
  const name =
    [user?.firstName, user?.lastName].filter(Boolean).join(" ").trim() ||
    user?.email ||
    "Your account";
  const initial = (name.trim()[0] ?? "U").toUpperCase();

  const signOut = async () => {
    if (onSignOut) {
      onSignOut();
      return;
    }
    if (busy) return;
    setBusy(true);
    try {
      const base = import.meta.env.VITE_OCD_URL?.trim() ?? "";
      await fetch(`${base}/api/logout`, { method: "POST", credentials: "include" });
      clearSessionLocalState();
      await refreshAuth(base);
    } catch {
      // Signing out locally is still better than trapping the user in the menu.
    } finally {
      setBusy(false);
    }
  };

  return (
    <DropdownShell
      label="Account menu"
      menuLabel="Account"
      align="right"
      trigger={
        <span
          aria-hidden="true"
          className="flex h-6 w-6 items-center justify-center rounded-pill bg-secondary text-[11px] font-semibold text-foreground"
        >
          {initial}
        </span>
      }
      triggerClassName="rounded-pill p-0.5"
      menuClassName="w-72"
    >
      {(close) => (
        <>
          <div className="border-b border-outline px-3 py-2">
            <div className="truncate text-xs font-semibold text-foreground">{name}</div>
            <div className="text-[11px] text-muted-foreground">{sessionLabel(auth)}</div>
          </div>
          {MENU_ENTRIES.map(({ label, section, icon: Icon }) => (
            <button
              key={section}
              type="button"
              role="menuitem"
              onClick={() => {
                onOpenSettings?.(section);
                close();
              }}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
            >
              <Icon className="icon-sm shrink-0" aria-hidden="true" />
              <span className="flex-1 truncate">{label}</span>
            </button>
          ))}
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              window.dispatchEvent(new Event(OPEN_HOTKEYS));
              close();
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
          >
            <Keyboard className="icon-sm shrink-0" aria-hidden="true" />
            <span className="flex-1 truncate">Keyboard shortcuts</span>
          </button>
          <div className="my-1 border-t border-outline" />
          <div className="px-3 pb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
            Appearance
          </div>
          <label className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs text-foreground">
            <span>Mode</span>
            <select
              aria-label="Mode"
              value={mode}
              onChange={(event) => {
                const next = event.target.value as AppMode;
                setModeState(next);
                setAppMode(next);
              }}
              className="rounded-control border border-outline bg-secondary px-1.5 py-0.5 text-[11px] text-foreground"
            >
              <option value="dark">Dark</option>
              <option value="light">Light</option>
              <option value="system">System</option>
            </select>
          </label>
          <label className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs text-foreground">
            <span>Color theme</span>
            <select
              aria-label="Color theme"
              value={themeId}
              onChange={(event) => updateChartPreferences({ themeId: event.target.value })}
              className="rounded-control border border-outline bg-secondary px-1.5 py-0.5 text-[11px] text-foreground"
            >
              <option value="">Match app</option>
              {Object.values(CHART_THEMES).map((theme) => (
                <option key={theme.id} value={theme.id}>
                  {theme.label}
                </option>
              ))}
            </select>
          </label>
          <div className="my-1 border-t border-outline" />
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              close();
              void signOut();
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
          >
            <LogOut className="icon-sm shrink-0" aria-hidden="true" />
            <span className="flex-1 truncate">Sign out</span>
          </button>
        </>
      )}
    </DropdownShell>
  );
}

function WorkspaceMenu({
  layouts = [],
  activeLayout,
  recentLayouts = [],
  onSelectLayout,
  onNewLayout,
}: {
  layouts?: string[];
  activeLayout?: string;
  recentLayouts?: string[];
  onSelectLayout?: (name: string) => void;
  onNewLayout?: () => void;
  onOpenLayout?: () => void;
}) {
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState("");
  const normalized = query.trim().toLowerCase();
  const matches = normalized
    ? layouts.filter((name) => name.toLowerCase().includes(normalized))
    : layouts;
  // Open tabs already list every layout; Recent only adds names not shown there.
  const recent = recentLayouts.filter((name) => !layouts.includes(name));
  return (
    <DropdownShell
      label="Workspace"
      menuLabel="Workspace"
      trigger={<ChevronDown className="icon-sm" aria-hidden="true" />}
      triggerClassName="px-1.5"
    >
      {(close) => (
        <>
          {searching ? (
            <div className="px-2 py-1.5">
              <input
                autoFocus
                aria-label="Search layouts"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="Search layouts"
                className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs text-foreground outline-none focus-visible:ring-1 focus-visible:ring-primary"
              />
            </div>
          ) : (
            <>
              <div className="px-3 pb-0.5 pt-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                Open tabs
              </div>
              {layouts.map((name) => (
                <button
                  key={name}
                  type="button"
                  role="menuitem"
                  aria-current={name === activeLayout ? "true" : undefined}
                  onClick={() => {
                    onSelectLayout?.(name);
                    close();
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
                >
                  <Layers className="icon-sm shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="flex-1 truncate">{name}</span>
                  {name === activeLayout && (
                    <span className="h-1.5 w-1.5 rounded-pill bg-primary" aria-hidden="true" />
                  )}
                </button>
              ))}
              <div className="px-3 pb-0.5 pt-1.5 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                Recent
              </div>
              {recent.map((name) => (
                <button
                  key={`recent-${name}`}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onSelectLayout?.(name);
                    close();
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
                >
                  <Clock className="icon-sm shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="flex-1 truncate">{name}</span>
                </button>
              ))}
              <div className="my-1 border-t border-outline" />
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  onNewLayout?.();
                  close();
                }}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
              >
                <Plus className="icon-sm" aria-hidden="true" />
                <span className="flex-1">New layout</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => setSearching(true)}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
              >
                <Search className="icon-sm" aria-hidden="true" />
                <span className="flex-1">Open layout</span>
              </button>
            </>
          )}
          {searching && (
            <>
              <div className="max-h-56 overflow-y-auto">
                {matches.length === 0 ? (
                  <div className="px-3 py-2 text-xs text-muted-foreground">No layouts found</div>
                ) : (
                  matches.map((name) => (
                    <button
                      key={`search-${name}`}
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        onSelectLayout?.(name);
                        close();
                      }}
                      className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
                    >
                      <Layers className="icon-sm shrink-0 text-muted-foreground" aria-hidden="true" />
                      <span className="flex-1 truncate">{name}</span>
                    </button>
                  ))
                )}
              </div>
              <div className="my-1 border-t border-outline" />
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  onNewLayout?.();
                  close();
                }}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
              >
                <Plus className="icon-sm" aria-hidden="true" />
                <span className="flex-1">New layout</span>
              </button>
            </>
          )}
        </>
      )}
    </DropdownShell>
  );
}

export type NewTabPreset =
  | "single"
  | "two-side"
  | "two-stacked"
  | "four"
  | "main-two";

const NEW_TAB_LAYOUTS: Array<{ id: NewTabPreset; label: string }> = [
  { id: "single", label: "Single chart" },
  { id: "two-side", label: "Two charts side by side" },
  { id: "two-stacked", label: "Two charts stacked" },
  { id: "four", label: "Four charts" },
  { id: "main-two", label: "Main + two small" },
];

function NewTabMenu({
  layouts = [],
  onPick,
  onSelectLayout,
}: {
  layouts?: string[];
  onPick?: (preset: NewTabPreset) => void;
  onSelectLayout?: (name: string) => void;
}) {
  return (
    <DropdownShell
      label="New tab"
      menuLabel="New tab layout"
      trigger={<Plus className="icon-sm" aria-hidden="true" />}
      triggerClassName="h-7 w-7 justify-center px-0 py-0"
      menuClassName="min-w-64"
    >
      {(close) => (
        <>
          <div className="px-3 pb-0.5 pt-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
            New tab with layout
          </div>
          {NEW_TAB_LAYOUTS.map((entry) => (
            <button
              key={entry.id}
              type="button"
              role="menuitem"
              onClick={() => {
                onPick?.(entry.id);
                close();
              }}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
            >
              <LayoutGrid className="icon-sm shrink-0 text-muted-foreground" aria-hidden="true" />
              <span className="flex-1 truncate">{entry.label}</span>
            </button>
          ))}
          {layouts.length > 0 && (
            <>
              <div className="my-1 border-t border-outline" />
              <div className="px-3 pb-0.5 pt-1 text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                Saved layouts
              </div>
              {layouts.map((name) => (
                <button
                  key={`saved-${name}`}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onSelectLayout?.(name);
                    close();
                  }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
                >
                  <Layers className="icon-sm shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="flex-1 truncate">{name}</span>
                </button>
              ))}
            </>
          )}
        </>
      )}
    </DropdownShell>
  );
}

export interface TopBarProps {
  modeSwitcher: ReactNode;
  children?: ReactNode;
  tabs?: ReactNode;
  onNewTab?: () => void;
  onNewLayoutChoice?: (preset: NewTabPreset) => void;
  onOpenSearch?: () => void;
  onOpenSettings?: (section: SettingsSection) => void;
  onSignOut?: () => void;
  onNewLayout?: () => void;
  onOpenLayout?: () => void;
  workspaceLayouts?: string[];
  activeLayout?: string;
  recentLayouts?: string[];
  onSelectLayout?: (name: string) => void;
}

/**
 * The shell's two rows (docs/design/SHELL.md §2-3, §9.1): row 1 mode, the
 * workspace dropdown, tabs, "+" layout choice, search, lock and the account
 * menu last; row 2 the chart toolbar controls handed in as children.
 */
export function TopBar({
  modeSwitcher,
  children,
  tabs,
  onNewTab,
  onNewLayoutChoice,
  onOpenSearch,
  onOpenSettings,
  onSignOut,
  onNewLayout,
  onOpenLayout,
  workspaceLayouts,
  activeLayout,
  recentLayouts,
  onSelectLayout,
}: TopBarProps) {
  return (
    <>
      <div
        data-testid="topbar-row-1"
        className="flex shrink-0 flex-nowrap items-center gap-1 overflow-hidden border-b border-outline bg-card px-2 py-1 text-xs"
      >
        {modeSwitcher}
        <WorkspaceMenu
          layouts={workspaceLayouts}
          activeLayout={activeLayout}
          recentLayouts={recentLayouts}
          onSelectLayout={onSelectLayout}
          onNewLayout={onNewLayout}
          onOpenLayout={onOpenLayout}
        />
        <div
          data-testid="workspace-tabs"
          className="flex min-w-0 shrink items-center gap-1 overflow-hidden"
        >
          {tabs}
        </div>
        <NewTabMenu
          layouts={workspaceLayouts}
          onPick={(preset) => {
            if (onNewLayoutChoice) onNewLayoutChoice(preset);
            else onNewTab?.();
          }}
          onSelectLayout={onSelectLayout}
        />
        <div className="min-w-2 flex-1" />
        <button
          type="button"
          aria-label="Search"
          title="Search (Ctrl+K)"
          onClick={onOpenSearch}
          className="flex h-7 w-7 shrink-0 items-center justify-center rounded-control text-muted-foreground transition-colors hover:bg-secondary hover:text-foreground"
        >
          <Search className="icon-sm" aria-hidden="true" />
        </button>
        <TradingLockControl variant="panel" />
        <AccountMenu onOpenSettings={onOpenSettings} onSignOut={onSignOut} />
      </div>
      <div
        data-testid="topbar-row-2"
        className="flex min-w-0 shrink-0 flex-nowrap items-center gap-1 overflow-hidden border-b border-outline bg-card px-2 py-1 text-xs"
      >
        {children}
      </div>
    </>
  );
}

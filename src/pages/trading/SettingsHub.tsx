import {
  CalendarDays,
  Camera,
  CandlestickChart,
  Crosshair,
  Database,
  Info,
  KeyRound,
  Layers,
  Newspaper,
  Palette,
  Plug,
  RotateCcw,
  ScrollText,
  Settings,
  Target,
  User,
  X,
} from "lucide-react";
import { useCallback, useEffect, useState, type ReactNode } from "react";

import { useChartPreferences, updateChartPreferences, type ChartPreferences } from "../../hooks/useChartPreferences.ts";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { readTraderPrefs, writeTraderPrefs } from "../../hooks/useTraderPreferences.ts";
import { useAuthStore } from "../../services/store.tsx";
import { clearSessionLocalState } from "../../ocd/session.ts";
import { OpenNetworkNotice } from "../../ocd/OpenNetwork.tsx";
import { refreshAuth, useOcdAuth } from "../../ocd/auth.ts";
import { toast } from "../../services/toast.ts";
import {
  AccountsTab,
  AccountTab,
  DraftsTab,
  ScriptRequestsTab,
  TokensTab,
} from "../../ocd/TradingGuard.tsx";
import { tradingApi, type TradingState } from "../../ocd/trading.ts";
import { TabBody, type JournalTabProps, type TabId } from "./ChartSettingsDialog.tsx";
import { RESET_BY_TAB } from "./chart-settings-resets.ts";
import { cn } from "../../lib/utils.ts";

export type AccountSection = "account" | "accounts" | "tokens" | "drafts" | "scripts";
export type SettingsSection = TabId | AccountSection;

export interface SettingsHubProps {
  open: boolean;
  initialSection?: SettingsSection;
  defaultSection?: SettingsSection;
  onClose: () => void;
  baseUrl?: string;
  selectedSymbol?: string;
  timeframe?: string;
  isDark?: boolean;
  prefs?: ChartPreferences;
  activePlugins?: string[];
  onTogglePlugin?: (id: string) => void;
  hasAccount?: boolean;
  journal?: JournalTabProps;
  onOpenNewsConfig?: () => void;
  onTradingChanged?: () => Promise<void>;
  onSignOut?: () => Promise<void>;
}

const HUB_SECTION_KEY = "settings_hub_section";

const SECTION_LABELS: Record<SettingsSection, string> = {
  appearance: "Appearance",
  colors: "Colors",
  trading: "Trading",
  events: "Events",
  calendar: "Calendar",
  challenge: "Challenge",
  data: "Data",
  sources: "Sources",
  journal: "Journal",
  strategy: "Strategy",
  account: "Profile and security",
  accounts: "Trading accounts",
  tokens: "Tokens",
  drafts: "Drafts",
  scripts: "Scripts",
  about: "About",
};

const SECTION_ICONS: Record<SettingsSection, ReactNode> = {
  appearance: <CandlestickChart className="h-3.5 w-3.5" />,
  colors: <Palette className="h-3.5 w-3.5" />,
  trading: <Crosshair className="h-3.5 w-3.5" />,
  events: <Newspaper className="h-3.5 w-3.5" />,
  calendar: <CalendarDays className="h-3.5 w-3.5" />,
  challenge: <Target className="h-3.5 w-3.5" />,
  data: <Database className="h-3.5 w-3.5" />,
  sources: <Plug className="h-3.5 w-3.5" />,
  journal: <Camera className="h-3.5 w-3.5" />,
  strategy: <ScrollText className="h-3.5 w-3.5" />,
  account: <User className="h-3.5 w-3.5" />,
  accounts: <Layers className="h-3.5 w-3.5" />,
  tokens: <KeyRound className="h-3.5 w-3.5" />,
  drafts: <ScrollText className="h-3.5 w-3.5" />,
  scripts: <Settings className="h-3.5 w-3.5" />,
  about: <Info className="h-3.5 w-3.5" />,
};

const GROUPS: Array<{ title: string; sections: SettingsSection[] }> = [
  { title: "Chart", sections: ["appearance", "colors", "trading", "events", "calendar", "challenge"] },
  { title: "Data", sections: ["data", "sources"] },
  { title: "Journal and strategy", sections: ["journal", "strategy"] },
  { title: "Access", sections: ["account", "accounts", "tokens", "drafts", "scripts"] },
];

const ACCOUNT_SECTIONS: SettingsSection[] = ["account", "accounts", "tokens", "drafts", "scripts"];
const ALL_SECTIONS: SettingsSection[] = [
  ...GROUPS.flatMap((group) => group.sections),
  "about",
];

function isVisibleSection(section: SettingsSection, isOcd: boolean, hyperliquid: boolean): boolean {
  if (ACCOUNT_SECTIONS.includes(section)) return isOcd;
  if (section === "challenge") return !hyperliquid;
  if (section === "data" || section === "sources" || section === "journal") return isOcd;
  return true;
}

function rememberedSection(userId?: string | null): SettingsSection | undefined {
  const raw = readTraderPrefs(userId)[HUB_SECTION_KEY];
  return ALL_SECTIONS.includes(raw as SettingsSection) ? (raw as SettingsSection) : undefined;
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : "Request failed";
}

export function SettingsHub({
  open,
  initialSection,
  defaultSection,
  onClose,
  baseUrl,
  selectedSymbol,
  timeframe,
  isDark,
  prefs: prefsProp,
  activePlugins: activePluginsProp,
  onTogglePlugin: onTogglePluginProp,
  hasAccount = false,
  journal,
  onOpenNewsConfig,
  onTradingChanged,
  onSignOut,
}: SettingsHubProps) {
  const isOcd = import.meta.env.VITE_OCD === "1";
  const hyperliquid = isHyperliquidMode();
  const userId = useAuthStore((s) => s.user?.id);
  const hookPrefs = useChartPreferences();
  const prefs = prefsProp ?? hookPrefs;
  const effectiveIsDark =
    isDark ?? (typeof document === "undefined" ? true : !document.documentElement.classList.contains("light"));
  const base = baseUrl ?? import.meta.env.VITE_OCD_URL?.trim() ?? "";

  const visible = (section: SettingsSection) => isVisibleSection(section, isOcd, hyperliquid);
  const firstVisible = ALL_SECTIONS.find(visible) ?? "appearance";

  const [section, setSection] = useState<SettingsSection>(() => {
    const requested = initialSection ?? rememberedSection(userId) ?? defaultSection;
    return requested && visible(requested) ? requested : firstVisible;
  });

  const [seenInitial, setSeenInitial] = useState(initialSection);
  if (initialSection !== seenInitial) {
    setSeenInitial(initialSection);
    if (initialSection && visible(initialSection)) setSection(initialSection);
  }

  useEffect(() => {
    if (!open || !visible(section)) return;
    const stored = readTraderPrefs(userId);
    if (stored[HUB_SECTION_KEY] !== section) {
      writeTraderPrefs({ ...stored, [HUB_SECTION_KEY]: section }, userId);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, section, userId]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  const auth = useOcdAuth();
  const [tradingState, setTradingState] = useState<TradingState | null>(null);

  const refreshTrading = useCallback(async () => {
    if (!isOcd) return;
    try {
      setTradingState(await tradingApi.state(base));
    } catch {
      setTradingState(null);
    } finally {
      await onTradingChanged?.();
    }
  }, [base, isOcd, onTradingChanged]);

  useEffect(() => {
    if (!open || !isOcd) return;
    let cancelled = false;
    void tradingApi
      .state(base)
      .then((next) => {
        if (!cancelled) setTradingState(next);
      })
      .catch(() => {
        if (!cancelled) setTradingState(null);
      });
    void refreshAuth(base);
    return () => {
      cancelled = true;
    };
  }, [open, base, isOcd]);

  async function signOut() {
    try {
      const response = await fetch(`${base}/api/logout`, {
        method: "POST",
        credentials: "include",
      });
      if (!response.ok) throw new Error(`Sign out failed (${response.status})`);
      clearSessionLocalState();
      await refreshAuth(base);
      await refreshTrading();
    } catch (error) {
      toast.error("Sign out failed", messageOf(error));
    }
  }

  if (!open) return null;

  const activeLabel = SECTION_LABELS[section];
  const activePlugins = activePluginsProp ?? prefs.activePlugins ?? [];
  const onTogglePlugin =
    onTogglePluginProp ??
    ((id: string) => {
      const next = activePlugins.includes(id)
        ? activePlugins.filter((plugin) => plugin !== id)
        : [...activePlugins, id];
      updateChartPreferences({ activePlugins: next });
    });
  const resetPayload = RESET_BY_TAB[section as TabId];
  const unlocked = tradingState?.unlocked ?? false;
  const pinSet = tradingState?.pinSet ?? false;

  return (
    <div
      data-testid="settings-hub-backdrop"
      className="fixed inset-0 z-[95] flex items-center justify-center bg-black/50 p-4"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-hub-title"
        className="flex h-[620px] w-[900px] max-h-[90vh] max-w-[94vw] flex-col overflow-hidden rounded-lg border border-border bg-card text-foreground shadow-2xl max-sm:h-screen max-sm:w-screen max-sm:max-h-none max-sm:max-w-none max-sm:rounded-none"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            <Settings className="h-4 w-4 text-muted-foreground" />
            <h2 id="settings-hub-title" className="text-sm font-semibold">
              Settings
            </h2>
          </div>
          <button
            type="button"
            aria-label="Close"
            onClick={onClose}
            className="rounded-md p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex min-h-0 flex-1">
          <nav
            aria-label="Settings sections"
            className="w-52 shrink-0 overflow-y-auto border-r border-border px-2 py-3"
          >
            {GROUPS.map((group) => {
              const sections = group.sections.filter(visible);
              if (sections.length === 0) return null;
              return (
                <div key={group.title} className="mb-3 last:mb-0">
                  <div className="px-2.5 pb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
                    {group.title}
                  </div>
                  {sections.map((id) => (
                    <button
                      key={id}
                      type="button"
                      aria-current={section === id ? "page" : undefined}
                      onClick={() => setSection(id)}
                      className={cn(
                        "flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs transition-colors",
                        section === id
                          ? "bg-primary/15 text-primary"
                          : "text-muted-foreground hover:bg-secondary hover:text-foreground",
                      )}
                    >
                      {SECTION_ICONS[id]}
                      {SECTION_LABELS[id]}
                    </button>
                  ))}
                </div>
              );
            })}
            {visible("about") && (
              <button
                type="button"
                aria-current={section === "about" ? "page" : undefined}
                onClick={() => setSection("about")}
                className={cn(
                  "flex w-full items-center gap-2 rounded px-2.5 py-1.5 text-left text-xs transition-colors",
                  section === "about"
                    ? "bg-primary/15 text-primary"
                    : "text-muted-foreground hover:bg-secondary hover:text-foreground",
                )}
              >
                {SECTION_ICONS.about}
                {SECTION_LABELS.about}
              </button>
            )}
          </nav>

          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            <h3 className="mb-3 text-sm font-semibold text-foreground">{activeLabel}</h3>
            {section === "account" && (
              <div className="space-y-4">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p className="text-xs text-muted-foreground">
                    Who you are signed in as, your password and PIN, sessions and data.
                  </p>
                  {isOcd && auth === "session" && (
                    <button
                      type="button"
                      onClick={() => void (onSignOut ? onSignOut() : signOut())}
                      className="rounded-md border border-border px-2 py-1 text-xs text-muted-foreground hover:bg-secondary hover:text-foreground"
                    >
                      Sign out
                    </button>
                  )}
                </div>
                {isOcd && auth === "network" && (
                  <OpenNetworkNotice baseUrl={base} onSignedIn={refreshTrading} />
                )}
                <AccountTab baseUrl={base} pinSet={pinSet} onChanged={refreshTrading} />
              </div>
            )}
            {section === "accounts" && <AccountsTab baseUrl={base} />}
            {section === "tokens" && <TokensTab baseUrl={base} unlocked={unlocked} />}
            {section === "drafts" && (
              <DraftsTab
                baseUrl={base}
                pinSet={pinSet}
                auth={auth}
                onChanged={refreshTrading}
              />
            )}
            {section === "scripts" && (
              <ScriptRequestsTab baseUrl={base} selectedSymbol={selectedSymbol} timeframe={timeframe} />
            )}
            {!ACCOUNT_SECTIONS.includes(section) && (
              <TabBody
                tab={section as TabId}
                props={{
                  prefs,
                  isDark: effectiveIsDark,
                  activePlugins,
                  onTogglePlugin,
                  onOpenNewsConfig: onOpenNewsConfig ?? (() => {}),
                  hasAccount,
                  journal,
                  onClose,
                }}
              />
            )}
          </div>
        </div>

        {resetPayload && (
          <div className="flex shrink-0 items-center justify-between border-t border-border px-4 py-2">
            <button
              type="button"
              onClick={() => updateChartPreferences(resetPayload)}
              className="flex items-center gap-1.5 text-[11px] text-muted-foreground hover:text-foreground"
            >
              <RotateCcw className="h-3 w-3" />
              Reset to defaults
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

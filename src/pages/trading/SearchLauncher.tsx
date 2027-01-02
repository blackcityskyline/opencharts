import { Search, Star, X } from "lucide-react";
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { cn } from "../../lib/utils.ts";
import {
  PALETTE_KEY,
  bindingOf,
  fuzzyMatch,
  keyFor,
  listCommands,
  subscribeCommands,
} from "../../lib/commands.ts";
import { INDICATOR_REGISTRY, type IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import { calendarApi, type CalendarEvent } from "../../ocd/calendar.ts";
import { OPEN_HOTKEYS } from "../../components/HotkeyEditor.tsx";
import { useTradingStore } from "../../services/store.tsx";
import { TerminalContext } from "../../terminal/use-terminal.ts";
import {
  EMPTY_SNAPSHOT,
  availableTabs,
  categoryLabel,
  chartSymbolsFromStorage,
  exchangeOptions,
  fetchArchiveDays,
  fetchLauncherSnapshots,
  filterAssets,
  formatChange,
  formatPrice,
  groupSymbols,
  kindLabel,
  loadRecentSymbols,
  normalizeTicker,
  parseRatio,
  quickFiltersFor,
  recordRecentSymbol,
  resolveSymbol,
  variantLabel,
  venueName,
  type LauncherSymbol,
  type LauncherTabId,
  type MarketSnapshot,
  type VariantGroup,
} from "./launcher-data.ts";
import { useWatchlistFavorites } from "./watchlist-favorites.ts";

const OPEN_CHART_SETTINGS = "oc:open-chart-settings";
const OPEN_SEARCH_EVENT = "oc:open-search";
const COMPARE_EVENT = "oc-compare-symbol";
const OPEN_NEW_TAB_EVENT = "oc-open-symbol-new-tab";

const SETTINGS_ITEMS: Array<[string, string]> = [
  ["appearance", "Appearance"],
  ["colors", "Colors"],
  ["trading", "Trading"],
  ["events", "Events"],
  ["calendar", "Calendar"],
  ["challenge", "Challenge"],
  ["data", "Data"],
  ["sources", "Sources"],
  ["journal", "Journal"],
  ["strategy", "Strategy"],
  ["about", "About"],
];

interface CommandItem {
  id: string;
  title: string;
  hint?: string;
  run: () => void;
}

function inOrderField(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    target.closest("[data-order-form], [data-order-panel]") !== null
  );
}

function inEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName.toLowerCase();
  if (tag === "input" || tag === "textarea" || tag === "select" || target.isContentEditable) {
    return true;
  }
  return target.closest('[data-order-form], [data-order-panel], [role="dialog"]') !== null;
}

function Sparkline({ closes, up }: { closes: readonly number[]; up: boolean | null }) {
  if (closes.length < 2) return <span className="text-muted-foreground">—</span>;
  const min = Math.min(...closes);
  const max = Math.max(...closes);
  const span = max - min || 1;
  const points = closes
    .map((close, index) => {
      const x = closes.length === 1 ? 0 : (index / (closes.length - 1)) * 46 + 1;
      const y = 14 - ((close - min) / span) * 12;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  return (
    <svg
      width="48"
      height="16"
      viewBox="0 0 48 16"
      aria-hidden="true"
      className={cn(
        "shrink-0",
        up == null ? "text-muted-foreground" : up ? "text-buy" : "text-sell",
      )}
    >
      <polyline
        points={points}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
        strokeLinecap="round"
      />
    </svg>
  );
}

function ChangeText({ value }: { value: number | null }) {
  if (value == null) return <span className="text-muted-foreground">—</span>;
  return (
    <span className={value > 0 ? "text-buy" : value < 0 ? "text-sell" : "text-muted-foreground"}>
      {formatChange(value)}
    </span>
  );
}

export function SearchLauncher({
  chartSymbols,
}: {
  /** Chart instruments to offer as compare baselines; derived from layouts when absent. */
  chartSymbols?: readonly string[];
}) {
  const symbols = useTradingStore((state) => state.symbols);
  const selectedSymbol = useTradingStore((state) => state.selectedSymbol);
  const terminal = useContext(TerminalContext);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [chipVisible, setChipVisible] = useState(true);
  const [tab, setTab] = useState<LauncherTabId>("all");
  const [quick, setQuick] = useState("all");
  const [exchanges, setExchanges] = useState<Set<string>>(new Set());
  const [compareBase, setCompareBase] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const [snapshots, setSnapshots] = useState<Record<string, MarketSnapshot>>({});
  const [historyDays, setHistoryDays] = useState<Record<string, number>>({});
  const [calendarEvents, setCalendarEvents] = useState<CalendarEvent[]>([]);
  const [chosenVariant, setChosenVariant] = useState<Record<string, string>>({});
  const [commandTick, setCommandTick] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const requestedRef = useRef<Set<string>>(new Set());

  const [watchlist, toggleWatchlist] = useWatchlistFavorites();

  useEffect(
    () =>
      subscribeCommands(() => {
        setCommandTick((value) => value + 1);
      }),
    [],
  );

  const resetForOpen = useCallback((initialQuery: string) => {
    setOpen(true);
    setQuery(initialQuery);
    setChipVisible(true);
    setTab("all");
    setQuick("all");
    setExchanges(new Set());
    setCompareBase(null);
    setActiveIndex(0);
  }, []);

  const close = useCallback(() => {
    setOpen(false);
    setQuery("");
    setActiveIndex(0);
  }, []);

  // Open from Ctrl+K, the row-1 search button / symbol click (oc:open-search),
  // and the 61.12 type-to-open shortcut on the chart.
  useEffect(() => {
    const onOpen = () => resetForOpen("");
    const onKey = (event: KeyboardEvent) => {
      if (bindingOf(event) === PALETTE_KEY) {
        if (inOrderField(event.target)) return;
        event.preventDefault();
        if (open) close();
        else resetForOpen("");
        return;
      }
      if (event.defaultPrevented || open || event.repeat) return;
      if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) return;
      if (inEditable(event.target)) return;
      const binding = bindingOf(event);
      const owned = listCommands().some(
        (command) =>
          keyFor(command) === binding && (!command.enabled || command.enabled()),
      );
      if (owned) return;
      event.preventDefault();
      resetForOpen(event.key);
    };
    window.addEventListener(OPEN_SEARCH_EVENT, onOpen);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener(OPEN_SEARCH_EVENT, onOpen);
      window.removeEventListener("keydown", onKey);
    };
  }, [open, close, resetForOpen]);

  useEffect(() => {
    if (open) inputRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    const now = Math.floor(Date.now() / 1000);
    void calendarApi
      .list({ from: now - 86400, to: now + 7 * 86400 })
      .then((events) => {
        if (!cancelled) setCalendarEvents(Array.isArray(events) ? events : []);
      })
      .catch(() => {
        if (!cancelled) setCalendarEvents([]);
      });
    void fetchArchiveDays().then((days) => {
      if (!cancelled) setHistoryDays(days);
    });
    return () => {
      cancelled = true;
    };
  }, [open]);

  const groups = useMemo(() => groupSymbols(symbols as readonly LauncherSymbol[]), [symbols]);
  const tabs = useMemo(
    () => availableTabs(groups, calendarEvents.length > 0),
    [groups, calendarEvents.length],
  );
  const activeTab: LauncherTabId = tabs.some((entry) => entry.id === tab) ? tab : "all";

  const quickFilters = useMemo(() => quickFiltersFor(groups), [groups]);
  const exchangesList = useMemo(() => exchangeOptions(groups), [groups]);
  const recent = useMemo(() => (open ? loadRecentSymbols() : []), [open]);
  const onChart = useMemo(() => {
    const list = chartSymbols ? [...chartSymbols] : chartSymbolsFromStorage(selectedSymbol);
    if (selectedSymbol && !list.includes(selectedSymbol)) list.unshift(selectedSymbol);
    return list.filter((value, index) => value && list.indexOf(value) === index);
  }, [chartSymbols, selectedSymbol]);

  const trimmed = query.trim();
  const commandMode = trimmed.startsWith(">");
  const commandNeedle = commandMode ? trimmed.slice(1).trim() : trimmed;
  const economyActive = activeTab === "economy";

  const commands = useMemo<CommandItem[]>(() => {
    void commandTick;
    const out: CommandItem[] = [];
    for (const command of listCommands()) {
      if (command.enabled && !command.enabled()) continue;
      out.push({
        id: `command:${command.id}`,
        title: command.title,
        hint: keyFor(command),
        run: () => command.run(),
      });
    }
    for (const [id, label] of SETTINGS_ITEMS) {
      out.push({
        id: `settings:${id}`,
        title: `Settings: ${label}`,
        hint: "open",
        run: () => window.dispatchEvent(new CustomEvent(OPEN_CHART_SETTINGS, { detail: id })),
      });
    }
    if (terminal) {
      for (const config of INDICATOR_REGISTRY) {
        out.push({
          id: `indicator:${config.type}`,
          title: `Add indicator: ${config.label} (${config.type})`,
          hint: config.pane,
          run: () => terminal.addIndicator(config.type as IndicatorType),
        });
      }
    }
    for (const mode of [
      { id: "trading", label: "Trading", key: "Alt+1" },
      { id: "lab", label: "Lab", key: "Alt+2" },
      { id: "journal", label: "Journal", key: "Alt+3" },
    ]) {
      out.push({
        id: `mode:${mode.id}`,
        title: `Go to ${mode.label} workspace`,
        hint: mode.key,
        run: () => {
          window.location.hash = mode.id;
        },
      });
    }
    out.push({
      id: "keys:editor",
      title: "Keyboard shortcuts",
      hint: "open hotkey editor",
      run: () => window.dispatchEvent(new Event(OPEN_HOTKEYS)),
    });
    return out;
  }, [terminal, commandTick]);

  const activeRatio = useMemo(() => {
    if (commandMode || economyActive) return null;
    const parsed = parseRatio(trimmed);
    if (!parsed) return null;
    const left = resolveSymbol(groups, parsed.left);
    const right = resolveSymbol(groups, parsed.right);
    if (!left || !right) return null;
    return { a: left, b: right };
  }, [commandMode, economyActive, trimmed, groups]);

  const filteredGroups = useMemo(() => {
    if (activeRatio || economyActive) return [];
    return filterAssets(
      groups,
      {
        tab: activeTab,
        quick,
        exchanges,
        query: trimmed,
        compareBaseline: compareBase,
      },
      recent,
    );
  }, [activeRatio, economyActive, groups, activeTab, quick, exchanges, trimmed, compareBase, recent]);

  const filteredCommands = useMemo(() => {
    const matches = commands.filter((command) => fuzzyMatch(command.title, commandNeedle));
    if (commandNeedle) {
      return matches
        .map((command, index) => ({
          command,
          index,
          exact: command.title.toLowerCase().includes(commandNeedle.toLowerCase()),
        }))
        .sort((a, b) => Number(b.exact) - Number(a.exact) || a.index - b.index)
        .map(({ command }) => command);
    }
    return matches;
  }, [commands, commandNeedle]);

  const showCommands =
    commandMode ||
    ((trimmed !== "" || groups.length === 0) &&
      !activeRatio &&
      !economyActive &&
      filteredGroups.length === 0);
  const listLength = activeRatio
    ? 1
    : economyActive
      ? calendarEvents.length
      : showCommands
        ? filteredCommands.length
        : filteredGroups.length;

  const highlightedGroup: VariantGroup | undefined =
    !activeRatio && !economyActive && !showCommands
      ? filteredGroups[Math.min(activeIndex, Math.max(0, filteredGroups.length - 1))]
      : undefined;
  const highlightedEvent =
    economyActive && calendarEvents.length > 0
      ? calendarEvents[Math.min(activeIndex, calendarEvents.length - 1)]
      : undefined;

  const names = useMemo(() => {
    if (!open || activeRatio || showCommands || economyActive) return [];
    const picked = new Set<string>();
    for (const group of filteredGroups.slice(0, 60)) {
      for (const variant of group.variants) picked.add(variant.name);
    }
    for (const variant of highlightedGroup?.variants ?? []) picked.add(variant.name);
    return [...picked];
  }, [open, activeRatio, showCommands, economyActive, filteredGroups, highlightedGroup]);
  const namesKey = names.join("|");

  useEffect(() => {
    if (!open || !namesKey) return;
    const list = namesKey.split("|");
    const unseen = list.filter((name) => !requestedRef.current.has(name));
    if (unseen.length === 0) return;
    let cancelled = false;
    void fetchLauncherSnapshots(unseen, Math.floor(Date.now() / 1000)).then((part) => {
      if (cancelled) return;
      for (const name of unseen) requestedRef.current.add(name);
      setSnapshots((previous) => ({ ...previous, ...part }));
    });
    return () => {
      cancelled = true;
    };
  }, [open, namesKey]);

  const snapshotOf = useCallback(
    (name: string): MarketSnapshot => {
      const base = snapshots[name] ?? EMPTY_SNAPSHOT;
      const days = historyDays[name] ?? historyDays[normalizeTicker(name)] ?? null;
      return { ...base, historyDays: days };
    },
    [snapshots, historyDays],
  );

  const chosenName = (group: VariantGroup): string => {
    const stored = chosenVariant[group.key];
    if (stored && group.variants.some((variant) => variant.name === stored)) return stored;
    return group.variants[0]!.name;
  };

  const runCommand = (command: CommandItem) => {
    close();
    command.run();
  };

  const runRatioCompare = () => {
    if (!activeRatio) return;
    const a = activeRatio.a.variant.name;
    const b = activeRatio.b.variant.name;
    useTradingStore.getState().setSelectedSymbol(a);
    recordRecentSymbol(a);
    recordRecentSymbol(b);
    window.dispatchEvent(new CustomEvent(COMPARE_EVENT, { detail: b }));
    close();
  };

  const chooseSymbol = (name: string, newTab: boolean) => {
    recordRecentSymbol(name);
    close();
    if (newTab) {
      window.dispatchEvent(new CustomEvent(OPEN_NEW_TAB_EVENT, { detail: { symbol: name } }));
      return;
    }
    useTradingStore.getState().setSelectedSymbol(name);
  };

  const onInputKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      close();
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((value) => (listLength === 0 ? 0 : Math.min(value + 1, listLength - 1)));
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((value) => Math.max(value - 1, 0));
      return;
    }
    if (event.key !== "Enter") return;
    event.preventDefault();
    if (activeRatio) {
      runRatioCompare();
      return;
    }
    if (economyActive) {
      close();
      return;
    }
    if (showCommands) {
      const command = filteredCommands[activeIndex];
      if (command) runCommand(command);
      return;
    }
    const group = filteredGroups[activeIndex];
    if (!group) return;
    chooseSymbol(chosenName(group), event.ctrlKey || event.metaKey || event.shiftKey);
  };

  if (!open) return null;

  const providerParts = (name: string): string[] => {
    const snapshot = snapshotOf(name);
    const parts: string[] = [];
    if (snapshot.live) parts.push("Live");
    if (snapshot.historyDays != null) parts.push(`${snapshot.historyDays}d history`);
    return parts;
  };

  return (
    <div
      className="fixed inset-0 z-[85] flex items-start justify-center bg-black/55 p-4 pt-[7vh]"
      onClick={close}
    >
      <div
        role="dialog"
        aria-label="Search launcher"
        className="flex max-h-[84vh] w-[min(1160px,96vw)] flex-col overflow-hidden rounded-panel border border-outline bg-card shadow-2xl"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="flex shrink-0 items-center gap-2 border-b border-outline px-4 py-3">
          <Search className="icon-md shrink-0 text-muted-foreground" aria-hidden="true" />
          {chipVisible && (
            <span className="inline-flex max-w-[220px] shrink-0 items-center gap-1 rounded-pill border border-outline bg-secondary/60 px-2 py-0.5 text-xs font-semibold text-foreground">
              <span className="truncate">{selectedSymbol}</span>
              <button
                type="button"
                aria-label={`Remove ${selectedSymbol} chip`}
                title="Remove"
                onClick={() => {
                  setChipVisible(false);
                  inputRef.current?.focus();
                }}
                className="rounded-pill p-0.5 text-muted-foreground hover:bg-background hover:text-foreground"
              >
                <X className="icon-xs" />
              </button>
            </span>
          )}
          <input
            ref={inputRef}
            aria-label="Search markets"
            value={query}
            placeholder="Search markets. Try gold volume, or a ratio like EURUSD/DXY"
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
            }}
            onKeyDown={onInputKeyDown}
            className="min-w-0 flex-1 bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground"
          />
          <span className="hidden shrink-0 text-[11px] text-muted-foreground sm:block">
            Ctrl+K from anywhere
          </span>
        </div>

        <div
          role="tablist"
          aria-label="Categories"
          className="flex shrink-0 flex-wrap items-center gap-1 border-b border-outline px-3 py-2"
        >
          {tabs.map((entry) => (
            <button
              key={entry.id}
              type="button"
              role="tab"
              aria-selected={activeTab === entry.id}
              onClick={() => {
                setTab(entry.id);
                setActiveIndex(0);
              }}
              className={cn(
                "rounded-pill border px-3 py-1 text-xs transition-colors",
                activeTab === entry.id
                  ? "border-outline bg-primary/15 font-semibold text-primary"
                  : "border-transparent text-muted-foreground hover:bg-secondary hover:text-foreground",
              )}
            >
              {entry.label}
            </button>
          ))}
        </div>

        <div className="grid min-h-0 flex-1 grid-cols-[190px_minmax(0,1fr)_280px] max-lg:grid-cols-[160px_minmax(0,1fr)]">
          <section
            aria-label="Browse"
            className="min-h-0 overflow-y-auto border-r border-outline px-3 py-3 text-xs"
          >
            <h3 className="mb-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Browse
            </h3>
            <div className="mb-3 space-y-1">
              {quickFilters.map((filter) => (
                <label key={filter.id} className="flex cursor-pointer items-center gap-2 text-foreground">
                  <input
                    type="checkbox"
                    checked={quick === filter.id}
                    onChange={(event) => {
                      setQuick(event.target.checked ? filter.id : "all");
                      setActiveIndex(0);
                    }}
                  />
                  <span>{filter.label}</span>
                </label>
              ))}
            </div>
            {exchangesList.length > 0 && (
              <div className="mb-3">
                <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
                  Exchanges
                </div>
                <div className="space-y-1">
                  {exchangesList.map((exchange) => (
                    <label
                      key={exchange.id}
                      className="flex cursor-pointer items-center gap-2 text-foreground"
                    >
                      <input
                        type="checkbox"
                        checked={exchanges.has(exchange.id)}
                        onChange={(event) => {
                          setExchanges((previous) => {
                            const next = new Set(previous);
                            if (event.target.checked) next.add(exchange.id);
                            else next.delete(exchange.id);
                            return next;
                          });
                          setActiveIndex(0);
                        }}
                      />
                      <span>{exchange.label}</span>
                    </label>
                  ))}
                </div>
              </div>
            )}
            {onChart.length > 0 && (
              <div>
                <div className="mb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
                  Compare on chart
                </div>
                <div className="space-y-1">
                  {onChart.map((symbol) => (
                    <label
                      key={symbol}
                      className="flex cursor-pointer items-center gap-2 text-foreground"
                    >
                      <input
                        type="checkbox"
                        checked={compareBase === symbol}
                        onChange={(event) => {
                          setCompareBase(event.target.checked ? symbol : null);
                          setActiveIndex(0);
                        }}
                      />
                      <span className="truncate">{symbol}</span>
                    </label>
                  ))}
                </div>
              </div>
            )}
          </section>

          <section aria-label="Assets" className="min-h-0 overflow-y-auto border-r border-outline">
            <h3 className="px-3 pt-3 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Assets
            </h3>
            {activeRatio ? (
              <div role="listbox" aria-label="Compare action" className="py-2">
                <div
                  role="option"
                  aria-selected="true"
                  aria-label={`Compare ${activeRatio.a.group.symbol} vs ${activeRatio.b.group.symbol}`}
                  onClick={runRatioCompare}
                  className="mx-2 flex cursor-pointer items-center gap-2 rounded-panel border border-outline bg-primary/10 px-3 py-2 text-sm text-foreground"
                >
                  <span className="font-semibold">
                    Compare {activeRatio.a.group.symbol} vs {activeRatio.b.group.symbol}
                  </span>
                  <span className="ml-auto text-[11px] text-muted-foreground">
                    {activeRatio.a.variant.name} / {activeRatio.b.variant.name}
                  </span>
                </div>
              </div>
            ) : economyActive ? (
              <div role="listbox" aria-label="Calendar" className="py-2">
                {calendarEvents.length === 0 && (
                  <p className="px-3 py-6 text-xs text-muted-foreground">No events.</p>
                )}
                {calendarEvents.map((event, index) => (
                  <div
                    key={`${event.id}:${index}`}
                    role="option"
                    aria-selected={index === activeIndex}
                    aria-label={event.title}
                    onClick={() => setActiveIndex(index)}
                    className={cn(
                      "mx-2 flex cursor-pointer items-center gap-2 rounded-panel px-3 py-1.5 text-xs",
                      index === activeIndex ? "bg-secondary text-foreground" : "text-muted-foreground",
                    )}
                  >
                    <span className="font-semibold text-foreground">{event.currency}</span>
                    <span className="truncate">{event.title}</span>
                    <span className="ml-auto text-[10px] uppercase">{event.impact}</span>
                  </div>
                ))}
              </div>
            ) : showCommands ? (
              <div role="listbox" aria-label="Commands" className="py-2">
                {filteredCommands.length === 0 && (
                  <p className="px-3 py-6 text-xs text-muted-foreground">No matches.</p>
                )}
                {filteredCommands.map((command, index) => (
                  <div
                    key={command.id}
                    role="option"
                    aria-selected={index === activeIndex}
                    aria-label={command.title}
                    onMouseEnter={() => setActiveIndex(index)}
                    onClick={() => runCommand(command)}
                    className={cn(
                      "mx-2 flex cursor-pointer items-center gap-2 rounded-panel px-3 py-1.5 text-xs",
                      index === activeIndex
                        ? "bg-secondary text-foreground"
                        : "text-muted-foreground hover:bg-secondary/60",
                    )}
                  >
                    <span className="truncate">{command.title}</span>
                    {command.hint && (
                      <span className="ml-auto shrink-0 text-[10px] tabular-nums text-muted-foreground/80">
                        {command.hint}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            ) : filteredGroups.length === 0 ? (
              <p className="px-3 py-8 text-center text-xs text-muted-foreground">
                No instruments match.
              </p>
            ) : (
              <div role="listbox" aria-label="Assets list" className="py-2">
                {filteredGroups.map((group, index) => {
                  const primary = group.variants[0]!;
                  const snapshot = snapshotOf(primary.name);
                  const starred = watchlist.has(primary.name);
                  const active = index === activeIndex;
                  return (
                    <div
                      key={group.key}
                      role="option"
                      aria-selected={active}
                      aria-label={group.symbol}
                      onMouseEnter={() => setActiveIndex(index)}
                      onClick={() => setActiveIndex(index)}
                      onDoubleClick={() => chooseSymbol(chosenName(group), false)}
                      className={cn(
                        "mx-2 grid cursor-pointer grid-cols-[20px_minmax(0,1fr)_48px_70px_58px] items-center gap-2 rounded-panel px-2 py-1.5 text-xs",
                        active ? "bg-secondary text-foreground" : "hover:bg-secondary/50",
                      )}
                    >
                      <button
                        type="button"
                        aria-label={
                          starred
                            ? `Remove ${group.symbol} from watchlist`
                            : `Add ${group.symbol} to watchlist`
                        }
                        aria-pressed={starred}
                        onClick={(event) => {
                          event.stopPropagation();
                          toggleWatchlist(primary.name);
                        }}
                        className={cn(
                          "rounded-control p-0.5 hover:bg-background",
                          starred ? "text-warning" : "text-muted-foreground/50 hover:text-warning",
                        )}
                      >
                        <Star className="icon-sm" fill={starred ? "currentColor" : "none"} />
                      </button>
                      <div className="min-w-0">
                        <div className="truncate font-bold tracking-tight">{group.symbol}</div>
                        <div className="flex min-w-0 items-center gap-1.5 text-[10px] text-muted-foreground">
                          {group.displayName && (
                            <span className="truncate">{group.displayName}</span>
                          )}
                          <span className="shrink-0">{categoryLabel(group.category)}</span>
                        </div>
                      </div>
                      <Sparkline
                        closes={snapshot.closes}
                        up={snapshot.changePct == null ? null : snapshot.changePct >= 0}
                      />
                      <span className="text-right font-mono tabular-nums">
                        {formatPrice(snapshot.price)}
                      </span>
                      <span className="text-right font-mono tabular-nums">
                        <ChangeText value={snapshot.changePct} />
                      </span>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          <section aria-label="Details" className="min-h-0 overflow-y-auto px-3 py-3 max-lg:hidden">
            <h3 className="mb-2 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Details
            </h3>
            {economyActive && highlightedEvent ? (
              <div className="space-y-1 text-xs">
                <div className="text-sm font-semibold text-foreground">{highlightedEvent.title}</div>
                <div className="text-muted-foreground">
                  {highlightedEvent.currency} · {highlightedEvent.impact}
                </div>
                <div className="text-muted-foreground">
                  Forecast {highlightedEvent.forecast || "—"} · Previous{" "}
                  {highlightedEvent.previous || "—"} · Actual {highlightedEvent.actual || "—"}
                </div>
              </div>
            ) : highlightedGroup ? (
              <>
                <div className="mb-2">
                  <div className="truncate text-sm font-semibold text-foreground">
                    {highlightedGroup.displayName ?? highlightedGroup.symbol}
                  </div>
                  <div className="mt-0.5 flex items-center gap-1.5 text-[10px] text-muted-foreground">
                    <span className="font-semibold text-foreground">{highlightedGroup.symbol}</span>
                    <span>{categoryLabel(highlightedGroup.category)}</span>
                  </div>
                </div>
                <div className="space-y-1.5">
                  {highlightedGroup.variants.map((variant) => {
                    const snapshot = snapshotOf(variant.name);
                    const active = chosenName(highlightedGroup) === variant.name;
                    return (
                      <button
                        key={variant.name}
                        type="button"
                        aria-label={variantLabel(variant)}
                        aria-pressed={active}
                        onClick={() => {
                          setChosenVariant((previous) => ({
                            ...previous,
                            [highlightedGroup.key]: variant.name,
                          }));
                        }}
                        onDoubleClick={() => chooseSymbol(variant.name, false)}
                        className={cn(
                          "grid w-full grid-cols-[minmax(0,1fr)_48px_62px_52px] items-center gap-1.5 rounded-panel border px-2 py-1.5 text-left text-[11px]",
                          active
                            ? "border-outline bg-primary/10"
                            : "border-outline hover:bg-secondary/60",
                        )}
                      >
                        <span className="min-w-0">
                          <span className="block truncate font-semibold text-foreground">
                            {venueName(variant)}
                          </span>
                          <span className="inline-flex rounded-pill border border-outline px-1.5 py-0.5 text-[9px] text-muted-foreground">
                            {kindLabel(variant)}
                          </span>
                        </span>
                        <Sparkline
                          closes={snapshot.closes}
                          up={snapshot.changePct == null ? null : snapshot.changePct >= 0}
                        />
                        <span className="text-right font-mono tabular-nums text-foreground">
                          {formatPrice(snapshot.price)}
                        </span>
                        <span className="text-right font-mono tabular-nums">
                          <ChangeText value={snapshot.changePct} />
                        </span>
                      </button>
                    );
                  })}
                </div>
                <div className="mt-3 flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() =>
                      window.dispatchEvent(
                        new CustomEvent(COMPARE_EVENT, {
                          detail: chosenName(highlightedGroup),
                        }),
                      )
                    }
                    className="rounded-panel border border-outline px-2.5 py-1 text-xs font-medium text-foreground hover:bg-secondary"
                  >
                    Compare
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      const name = chosenName(highlightedGroup);
                      toggleWatchlist(name);
                    }}
                    className="rounded-panel border border-outline px-2.5 py-1 text-xs font-medium text-foreground hover:bg-secondary"
                  >
                    {watchlist.has(chosenName(highlightedGroup))
                      ? "Remove from watchlist"
                      : "Add to watchlist"}
                  </button>
                </div>
                <p className="mt-2 text-[10px] text-muted-foreground">
                  {(() => {
                    const parts = providerParts(chosenName(highlightedGroup));
                    return parts.length > 0 ? parts.join(" · ") : "—";
                  })()}
                </p>
              </>
            ) : activeRatio ? (
              <p className="text-xs text-muted-foreground">
                Compare {activeRatio.a.group.symbol} against {activeRatio.b.group.symbol} on the
                chart.
              </p>
            ) : (
              <p className="text-xs text-muted-foreground">
                Highlight an instrument to see its venues and actions.
              </p>
            )}
          </section>
        </div>

        <footer className="flex shrink-0 items-center gap-4 border-t border-outline px-4 py-2 text-[11px] text-muted-foreground">
          <span>↑↓ navigate</span>
          <span>Enter open</span>
          <span>Esc close</span>
        </footer>
      </div>
    </div>
  );
}

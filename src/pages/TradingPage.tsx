import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { safeStorage } from "../lib/safe-storage.ts";
import type { PlaceOrderInput } from "../services/schemas.ts";
import { getChartPreferencesFromStorage, updateChartPreferences } from "../hooks/useChartPreferences.ts";
import { useAppAppearance } from "../hooks/useAppearance.ts";
import { useAlertLog } from "../ocd/alerts.ts";
import { useAuthStore, useTradingStore } from "../services/store.tsx";
import { readTraderPrefs, writeTraderPrefs } from "../hooks/useTraderPreferences.ts";
import { toast } from "../services/toast.ts";
import { useTerminal } from "../terminal/use-terminal.ts";
import { BottomPanel } from "./trading/BottomPanel.tsx";
import { OPEN_CHART_SETTINGS } from "./trading/ChartPanel.tsx";
import { OPEN_ORDER_PANEL } from "./trading/settings-event.ts";
import { ChartGrid } from "./trading/ChartGrid.tsx";
import { ChartToolbar, type ChartToolbarProps } from "./trading/ChartToolbar.tsx";
import { clampPanelSize, PanelResizeHandle } from "./trading/PanelResizeHandle.tsx";
import { UiBridge } from "../ocd/UiBridge.tsx";
import { TradingOverlays } from "../components/trading/TradingOverlays.tsx";
import { chartThemeFor, REPLAY_ENABLED } from "./trading/constants.ts";
import { collectAlerts, withoutAlert } from "./trading/alerts-view.ts";
import { toggleReplayArming } from "./trading/replay-actions.ts";
import { replayDateForBar } from "./trading/replay-start.ts";
import { defaultLabSymbol } from "../lib/default-symbol.ts";
import { cancelSend } from "../lib/trade-actions.ts";
import { WatchlistPanel } from "./trading/WatchlistPanel.tsx";
import { PanelSkeleton } from "../components/ui/panel-skeleton.tsx";
import { hexToHslTriplet } from "./trading/utils.ts";
import { registerCommand, unregisterCommand } from "../lib/commands.ts";
import { settingsSync, SETTINGS_BOOTSTRAP } from "../lib/settings-sync.ts";
import { ListTree, X } from "lucide-react";
import { ModeSwitcher, useWorkspaceMode } from "./trading/WorkspaceMode.tsx";
import { TopBar, type NewTabPreset } from "./trading/TopBar.tsx";
import { WorkspaceTabs } from "./trading/WorkspaceTabs.tsx";
import { LAB_SIDEBAR_PANELS, useLabLayoutPrefs } from "./trading/lab-layout.ts";
import {
  applyLayoutAction,
  dispatchLayoutAction,
  initialWorkspaceStore,
  loadRecentLayouts,
  nextLayoutName,
  recordRecentLayout,
  workspaceLayoutsKey,
  LAYOUTS_CHANGED_EVENT,
  type LayoutAction,
} from "./trading/workspace-tabs.ts";
import { serializeLayouts, type StoredLayouts } from "./trading/chart-layouts.ts";
import type { SettingsSection } from "./trading/SettingsHub.tsx";
import { LabPositionTradeController } from "./trading/LabPositionTradeController.tsx";

/**
 * The default terminal layout.
 *
 * All shared state comes from `<TerminalProvider>` (see src/terminal/context)
 * — this component only arranges the panels and owns the layout: panel sizes,
 * which tab is open, what is visible. Applications that want a different
 * arrangement compose the panels from `src/terminal/panels.tsx` instead of
 * modifying this file.
 */

/** Height of the bottom panel's tab/tool row — the panel folds down to it. */
const MIN_BOTTOM_PANEL_HEIGHT = 28;
const MIN_ORDER_PANEL_WIDTH = 260;
const MAX_ORDER_PANEL_WIDTH = 480;
const ORDER_PANEL_WIDTH_PREF = "orderPanelWidth";

function orderPanelDefaultWidth(): number {
  return typeof window !== "undefined" && window.innerWidth >= 1280 ? 320 : 280;
}

function orderPanelMaxWidth(): number {
  const viewport = typeof window === "undefined" ? 1280 : window.innerWidth;
  return Math.max(
    MIN_ORDER_PANEL_WIDTH,
    Math.min(MAX_ORDER_PANEL_WIDTH, Math.floor(viewport * 0.4)),
  );
}

function readOrderPanelWidth(userId: string | null | undefined): number {
  const raw = readTraderPrefs(userId)[ORDER_PANEL_WIDTH_PREF];
  const saved = raw ? Number.parseInt(raw, 10) : Number.NaN;
  const fallback = Number.isFinite(saved) ? saved : orderPanelDefaultWidth();
  return clampPanelSize(fallback, MIN_ORDER_PANEL_WIDTH, orderPanelMaxWidth());
}

// The positions panel and the alert editor are opened from the toolbar or a
// position row, never needed for the first candle (docs/ROADMAP.md → 47.1).
const PositionsPanel = lazy(() =>
  import("./trading/PositionsPanel.tsx").then((module) => ({ default: module.PositionsPanel })),
);
const AlertDialog = lazy(() =>
  import("./trading/IndicatorLegends.tsx").then((module) => ({ default: module.AlertDialog })),
);

// The order ticket, depth, alerts, news widgets, replay transport and the
// mobile sheet are all opened by an action; none is needed to draw the first
// candle. One chunk apiece, the same shape as the panels above (47.1).
const OrderPanel = lazy(() =>
  import("./trading/OrderPanel.tsx").then((module) => ({ default: module.OrderPanel })),
);
const DOMPanel = lazy(() =>
  import("./trading/DOMPanel.tsx").then((module) => ({ default: module.DOMPanel })),
);
const AlertsPanel = lazy(() =>
  import("./trading/AlertsPanel.tsx").then((module) => ({ default: module.AlertsPanel })),
);
const ReplayTransport = lazy(() =>
  import("./trading/ReplayTransport.tsx").then((module) => ({ default: module.ReplayTransport })),
);
const MarketNewsFeed = lazy(() =>
  import("../components/TradingPowerFeatures.tsx").then((module) => ({
    default: module.NewsFeed,
  })),
);
const TradingViewTechnicalAnalysis = lazy(() =>
  import("../components/TradingViewWidgets.tsx").then((module) => ({
    default: module.TradingViewTechnicalAnalysis,
  })),
);
const MobileAccountBar = lazy(() =>
  import("../components/MobileTradingPanel.tsx").then((module) => ({
    default: module.MobileAccountBar,
  })),
);
const MobileTradingPanel = lazy(() =>
  import("../components/MobileTradingPanel.tsx").then((module) => ({
    default: module.MobileTradingPanel,
  })),
);
const MarketClosedBanner = lazy(() =>
  import("./trading/MarketClosedBanner.tsx").then((module) => ({
    default: module.MarketClosedBanner,
  })),
);
const LabPanel = lazy(() =>
  import("./trading/LabPanel.tsx").then((module) => ({ default: module.LabPanel })),
);
const OcdJournalPanel = lazy(() =>
  import("./trading/OcdJournalPanel.tsx").then((module) => ({
    default: module.OcdJournalPanel,
  })),
);
const TradeJournalPanel = lazy(() =>
  import("../components/trading-dialogs/TradeJournalPanel.tsx").then((module) => ({
    default: module.TradeJournalPanel,
  })),
);
const SettingsHub = lazy(() =>
  import("./trading/SettingsHub.tsx").then((module) => ({ default: module.SettingsHub })),
);
const CalendarPanel = lazy(() =>
  import("./trading/CalendarPanel.tsx").then((module) => ({ default: module.CalendarPanel })),
);
const AccountsPanel = lazy(() =>
  import("./trading/AccountsPanel.tsx").then((module) => ({ default: module.AccountsPanel })),
);

type BottomTab =
  | "positions"
  | "orders"
  | "history"
  | "transactions"
  | "accounts"
  | "journal"
  | "calendar"
  | "news";
type RightPanelTab =
  | "order"
  | "dom"
  | "positions"
  | "watchlist"
  | "alerts"
  | "news"
  | "tv-analysis"
  | "calendar"
  | "accounts";

interface PanelsDoc {
  bottomTab?: BottomTab;
  rightPanel?: RightPanelTab;
  showRightPanel?: boolean;
  watchlistOpen?: boolean;
  zen?: boolean;
  pinnedPanels?: RightPanelTab[];
}

const PANELS_KEY = "oc_terminal_panels";
const BOTTOM_TABS: BottomTab[] = [
  "positions",
  "orders",
  "history",
  "transactions",
  "accounts",
  "journal",
  "calendar",
  "news",
];
const RIGHT_PANELS: RightPanelTab[] = [
  "order",
  "dom",
  "positions",
  "watchlist",
  "alerts",
  "news",
  "tv-analysis",
  "calendar",
  "accounts",
];

/** A panel layout from anywhere (cache, server doc), validated field by field. */
function cleanPanels(raw: unknown): PanelsDoc {
  if (!raw || typeof raw !== "object") return {};
  const doc = raw as PanelsDoc;
  const pinnedPanels = Array.isArray(doc.pinnedPanels)
    ? doc.pinnedPanels.filter(
        (panel): panel is RightPanelTab =>
          typeof panel === "string" && RIGHT_PANELS.includes(panel as RightPanelTab),
      )
    : undefined;
  return {
    ...(BOTTOM_TABS.includes(doc.bottomTab as BottomTab) ? { bottomTab: doc.bottomTab } : {}),
    ...(RIGHT_PANELS.includes(doc.rightPanel as RightPanelTab)
      ? { rightPanel: doc.rightPanel }
      : {}),
    ...(typeof doc.showRightPanel === "boolean" ? { showRightPanel: doc.showRightPanel } : {}),
    ...(typeof doc.watchlistOpen === "boolean" ? { watchlistOpen: doc.watchlistOpen } : {}),
    ...(typeof doc.zen === "boolean" ? { zen: doc.zen } : {}),
    ...(pinnedPanels ? { pinnedPanels } : {}),
  };
}

/** The cached panel layout, validated against the known tab names. */
function readPanelsCache(): PanelsDoc {
  return cleanPanels(safeStorage.getJSON<PanelsDoc>(PANELS_KEY, {}));
}

function readPanelsCacheFrom(doc: unknown): PanelsDoc {
  return cleanPanels(doc);
}

export function TradingPage() {
  // Shared terminal state lives in <TerminalProvider>; this component is the
  // default layout on top of it. Panel sizes, tab selection and visibility are
  // layout concerns, so they stay here.
  const {
    selectedSymbol,
    setSelectedSymbol,
    symbols,
    symbolInfo,
    pipDigits,
    tick,
    isDark,
    timeframe,
    setTimeframe: handleTimeframeChange,
    candles,
    liveCandle,
    replayCandles,
    replayTradeEvents,
    isReplaying,
    chartPrefs,
    activeIndicators,
    toggleIndicator,
    removeIndicator,
    updateIndicatorParams,
    updateIndicatorPane,
    updateIndicator,
    addIndicator,
    duplicateIndicator,
    reorderIndicator,
    setIndicators,
    clearIndicators: handleClearIndicators,
    activePlugins,
    togglePlugin: handleTogglePlugin,
    setPlugins: handleSetPlugins,
    cycleMagnetMode,
    drawingTool,
    setDrawingTool,
    drawings,
    addDrawing,
    updateDrawing,
    updateDrawings,
    removeDrawing,
    removeDrawings,
    clearDrawings,
    undoDrawing,
    redoDrawing,
    activeAccountId,
    account,
    positions,
    orders,
    positionPnl,
    chartPositions,
    chartOrders,
    isFeedConnected,
    oneClick,
    toggleOneClick,
    soundMuted,
    toggleSoundMute,
    onOrderSuccess,
    requestOrderConfirmation: setConfirmOrder,
    submitOrderDirect,
    quickOrder: handleQuickOrder,
    modifyPositionLevels: handleChartModifyPosition,
    editPosition: setModifyingPosition,
    editOrder: setModifyingOrder,
    journalEntries,
    journalLoading,
    createJournal,
    updateJournal,
    deleteJournal,
  } = useTerminal();
  const viewerId = useAuthStore((s) => s.user?.id);
  // loadSymbols runs before the terminal mounts; prefer that list so the Lab's
  // first-run default never waits on the query cache.
  const storedSymbols = useTradingStore((s) => s.symbols);
  useAppAppearance();

  // The chart owns the surface color. A background picked in Chart Settings
  // (or restored from a template) must repaint the panels too, otherwise the
  // terminal shows two plates. Mirror it onto the theme properties panels use.
  const chartTheme = chartThemeFor(chartPrefs.themeId, isDark);
  const chartBackground = chartPrefs.colorBackground || chartTheme.colors.background;
  // 61.1: the order bar, risk bar and price legend read this pair. A theme
  // that does not declare one falls back to the neutral default of global.css.
  const tradeLong = chartTheme.trade?.long;
  const tradeShort = chartTheme.trade?.short;
  useEffect(() => {
    const root = document.querySelector<HTMLElement>(".opencharts");
    if (!root) return;
    const hsl = hexToHslTriplet(chartBackground);
    if (hsl) {
      root.style.setProperty("--background", hsl);
      root.style.setProperty("--card", hsl);
    }
    for (const [name, colour] of [
      ["--buy", tradeLong],
      ["--sell", tradeShort],
    ] as const) {
      const triplet = colour ? hexToHslTriplet(colour) : null;
      if (triplet) root.style.setProperty(name, triplet);
      else root.style.removeProperty(name);
    }
  }, [chartBackground, tradeLong, tradeShort]);

  // ── Layout state ──
  // 69.5: the panel layout follows the account (settings ns `panels`), with
  // this local key as the offline cache the bootstrap keeps fresh.
  const [showIndicatorMenu, setShowIndicatorMenu] = useState(false);
  /** Indicator whose settings sit in the floating panel over the chart. */
  const [indicatorSettingsUid, setIndicatorSettingsUid] = useState<string | null>(null);
  const [bottomTab, setBottomTab] = useState<BottomTab>(
    () => readPanelsCache().bottomTab ?? "positions",
  );
  // A chart bubble's popover link opens the Calendar tab under the chart.
  useEffect(() => {
    const open = () => setBottomTab("calendar");
    window.addEventListener("oc-calendar-open", open);
    return () => window.removeEventListener("oc-calendar-open", open);
  }, []);
  const [rightPanel, setRightPanel] = useState<RightPanelTab>(
    () => readPanelsCache().rightPanel ?? "order",
  );
  /** Alert the side panel is editing; the dialog is shared with the legend. */
  const [editingAlert, setEditingAlert] = useState<{ uid: string; id: string } | null>(null);
  const [showRightPanel, setShowRightPanel] = useState(
    () => readPanelsCache().showRightPanel ?? true,
  );
  const [pinnedPanels, setPinnedPanels] = useState<RightPanelTab[]>(
    () => readPanelsCache().pinnedPanels ?? ["order"],
  );
  /** The unpinned panel opened on demand; it closes on Esc or an outside click. */
  const [onDemandPanel, setOnDemandPanel] = useState<RightPanelTab | null>(null);
  const [settingsSection, setSettingsSection] = useState<SettingsSection | null>(null);
  const [mobilePanelOpen, setMobilePanelOpen] = useState(false);
  /** 61.2: the watchlist drawer below the desktop breakpoint. */
  const [watchlistOpen, setWatchlistOpen] = useState(
    () => readPanelsCache().watchlistOpen ?? false,
  );
  /** 61.2 `ui.zen`: hide every panel without touching the saved layout. */
  const [zen, setZen] = useState(() => readPanelsCache().zen ?? false);
  const labLayout = useLabLayoutPrefs();
  const { mode, setMode } = useWorkspaceMode();
  useEffect(() => {
    // A preview staged in one workspace must never confirm in another.
    cancelSend();
  }, [mode]);
  useEffect(() => {
    const open = () => {
      setRightPanel("order");
      setShowRightPanel(true);
      setZen(false);
    };
    window.addEventListener(OPEN_ORDER_PANEL, open);
    return () => window.removeEventListener(OPEN_ORDER_PANEL, open);
  }, []);
  const [labAccountId, setLabAccountId] = useState<string | null>(
    () => readTraderPrefs(viewerId).workspace_lab_account || null,
  );
  const marketPrice =
    replayCandles?.at(-1)?.close ??
    (tick ? (tick.bid + tick.ask) / 2 : (candles?.at(-1)?.close ?? null));
  const modeSwitcher = <ModeSwitcher mode={mode} onChange={setMode} />;
  const openSearch = () => window.dispatchEvent(new Event("oc:open-search"));

  // ── 80.3: workspace tabs, saved layouts per workspace ──
  const workspaceName = mode === "lab" ? "lab" : "trading";
  // 80.5: a fresh Lab opens on a symbol its sources actually serve, never an
  // arbitrary listing; an explicit saved Lab layout still wins.
  const sourceSymbols = storedSymbols.length > 0 ? storedSymbols : symbols;
  const workspaceSeed =
    workspaceName === "lab"
      ? (defaultLabSymbol(sourceSymbols) ?? selectedSymbol)
      : selectedSymbol;
  const lastLoadedBar = (replayCandles ?? candles ?? []).at(-1);
  const lastBarDate =
    lastLoadedBar && typeof lastLoadedBar.time === "number" && Number.isFinite(lastLoadedBar.time)
      ? replayDateForBar(lastLoadedBar.time)
      : undefined;
  const firstLoadedBar = (candles ?? [])[0];
  const historyStartDate =
    firstLoadedBar &&
    typeof firstLoadedBar.time === "number" &&
    Number.isFinite(firstLoadedBar.time)
      ? replayDateForBar(firstLoadedBar.time)
      : undefined;
  const lastLoadedCandle = (candles ?? []).at(-1);
  const historyEndDate =
    lastLoadedCandle &&
    typeof lastLoadedCandle.time === "number" &&
    Number.isFinite(lastLoadedCandle.time)
      ? replayDateForBar(lastLoadedCandle.time)
      : undefined;
  const workspaceStateKey = `${viewerId ?? "anon"}:${workspaceName}`;
  const [workspaceState, setWorkspaceState] = useState<{
    key: string;
    doc: StoredLayouts;
    recent: string[];
  }>(() => ({
    key: workspaceStateKey,
    doc: initialWorkspaceStore(viewerId, workspaceName, workspaceSeed, timeframe),
    recent: loadRecentLayouts(viewerId, workspaceName),
  }));
  // A workspace or user switch reads that scope's saved layouts in render;
  // the first grid event then makes it the stored state.
  const workspaceDoc =
    workspaceState.key === workspaceStateKey
      ? workspaceState.doc
      : initialWorkspaceStore(viewerId, workspaceName, workspaceSeed, timeframe);
  const recentLayouts =
    workspaceState.key === workspaceStateKey
      ? workspaceState.recent
      : loadRecentLayouts(viewerId, workspaceName);
  const setWorkspaceDoc = (doc: StoredLayouts) => {
    setWorkspaceState((previous) => ({
      key: workspaceStateKey,
      doc,
      recent:
        previous.key === workspaceStateKey
          ? previous.recent
          : loadRecentLayouts(viewerId, workspaceName),
    }));
  };
  const setRecentLayouts = (recent: string[]) => {
    setWorkspaceState((previous) => ({
      key: workspaceStateKey,
      doc:
        previous.key === workspaceStateKey
          ? previous.doc
          : initialWorkspaceStore(viewerId, workspaceName, workspaceSeed, timeframe),
      recent,
    }));
  };
  useEffect(() => {
    const onChange = (event: Event) => {
      const detail = (event as CustomEvent<{ workspace: string; store: StoredLayouts }>).detail;
      if (!detail || detail.workspace !== workspaceName) return;
      setWorkspaceState((previous) => ({
        key: workspaceStateKey,
        doc: detail.store,
        recent:
          previous.key === workspaceStateKey
            ? previous.recent
            : loadRecentLayouts(viewerId, workspaceName),
      }));
    };
    window.addEventListener(LAYOUTS_CHANGED_EVENT, onChange);
    return () => window.removeEventListener(LAYOUTS_CHANGED_EVENT, onChange);
  }, [workspaceName, workspaceStateKey, viewerId]);
  const persistLocalWorkspace = (next: StoredLayouts) => {
    safeStorage.setItem(
      workspaceLayoutsKey(viewerId, workspaceName),
      serializeLayouts(next),
    );
  };
  const runLayoutAction = (action: LayoutAction): StoredLayouts => {
    const next = applyLayoutAction(workspaceDoc, action);
    if (mode === "journal") {
      setWorkspaceDoc(next);
      persistLocalWorkspace(next);
    } else {
      dispatchLayoutAction(workspaceName, action);
    }
    return next;
  };
  const switchTerminalToLayout = (target: StoredLayouts["layouts"][number] | undefined) => {
    if (!target) return;
    const first = target.cells[0];
    if (first) {
      if (first.symbol !== selectedSymbol) setSelectedSymbol(first.symbol);
      if (first.timeframe !== timeframe || first.symbol !== selectedSymbol) {
        handleTimeframeChange(first.timeframe, first.symbol);
      }
    }
    if (target.indicators) setIndicators(target.indicators);
  };
  // Restore the active tab's symbol and interval on load and when switching
  // Terminal ↔ Lab, once per workspace view.
  const workspaceSyncedRef = useRef<string | null>(null);
  const switchTerminalRef = useRef(switchTerminalToLayout);
  useEffect(() => {
    switchTerminalRef.current = switchTerminalToLayout;
  });
  useEffect(() => {
    if (workspaceSyncedRef.current === workspaceStateKey) return;
    workspaceSyncedRef.current = workspaceStateKey;
    switchTerminalRef.current(
      workspaceDoc.layouts.find((layout) => layout.name === workspaceDoc.active),
    );
  }, [workspaceStateKey, workspaceDoc]);
  const activateWorkspaceLayout = (name: string) => {
    const target = workspaceDoc.layouts.find((layout) => layout.name === name);
    if (!target) return;
    runLayoutAction({
      type: "activate",
      name,
      snapshot: {
        symbol: selectedSymbol,
        timeframe,
        drawings,
        indicators: activeIndicators,
      },
    });
    switchTerminalToLayout(target);
    setRecentLayouts(recordRecentLayout(name, viewerId, workspaceName));
  };
  const createWorkspaceLayout = (preset: NewTabPreset = "single") => {
    const shape: { count: number; tiling?: "grid" | "scroll" | "master" } =
      preset === "two-side"
        ? { count: 2 }
        : preset === "two-stacked"
          ? { count: 2, tiling: "scroll" }
          : preset === "four"
            ? { count: 4 }
            : preset === "main-two"
              ? { count: 3, tiling: "master" }
              : { count: 1 };
    const snapshot: LayoutAction = {
      type: "activate",
      name: workspaceDoc.active,
      snapshot: {
        symbol: selectedSymbol,
        timeframe,
        drawings,
        indicators: activeIndicators,
      },
    };
    if (mode === "journal") {
      const withSnapshot = applyLayoutAction(workspaceDoc, snapshot);
      const name = nextLayoutName(withSnapshot);
      const next = applyLayoutAction(withSnapshot, {
        type: "new",
        name,
        symbol: selectedSymbol,
        timeframe,
        ...shape,
      });
      setWorkspaceDoc(next);
      persistLocalWorkspace(next);
      setRecentLayouts(recordRecentLayout(name, viewerId, workspaceName));
      return;
    }
    dispatchLayoutAction(workspaceName, snapshot);
    const name = nextLayoutName(workspaceDoc);
    dispatchLayoutAction(workspaceName, {
      type: "new",
      name,
      symbol: selectedSymbol,
      timeframe,
      ...shape,
    });
    setRecentLayouts(recordRecentLayout(name, viewerId, workspaceName));
  };
  const closeWorkspaceLayout = (name: string) => {
    const closingActive = workspaceDoc.active === name;
    const next = runLayoutAction({ type: "close", name });
    if (closingActive) {
      switchTerminalToLayout(next.layouts.find((layout) => layout.name === next.active));
    }
  };
  const renameWorkspaceLayout = (from: string, to: string) => {
    runLayoutAction({ type: "rename", from, to });
  };
  const reorderWorkspaceLayouts = (from: number, to: number) => {
    runLayoutAction({ type: "reorder", from, to });
  };
  const workspaceTabs = (
    <WorkspaceTabs
      layouts={workspaceDoc.layouts}
      active={workspaceDoc.active}
      onActivate={activateWorkspaceLayout}
      onClose={closeWorkspaceLayout}
      onRename={renameWorkspaceLayout}
      onReorder={reorderWorkspaceLayouts}
    />
  );
  const workspaceBar = {
    tabs: workspaceTabs,
    workspaceLayouts: workspaceDoc.layouts.map((layout) => layout.name),
    activeLayout: workspaceDoc.active,
    recentLayouts,
    onSelectLayout: activateWorkspaceLayout,
    onNewLayout: () => createWorkspaceLayout(),
    onNewTab: () => createWorkspaceLayout(),
    onNewLayoutChoice: createWorkspaceLayout,
  };
  const pickPanel = (panel: RightPanelTab) => {
    setRightPanel(panel);
    setShowRightPanel(true);
    setOnDemandPanel(pinnedPanels.includes(panel) ? null : panel);
  };
  const closeOnDemandPanel = useCallback(() => {
    setOnDemandPanel(null);
    if (pinnedPanels.length > 0) setRightPanel(pinnedPanels[0]!);
    else setShowRightPanel(false);
  }, [pinnedPanels]);
  const togglePinPanel = (panel: RightPanelTab) => {
    const pinned = pinnedPanels.includes(panel);
    const next = pinned
      ? pinnedPanels.filter((item) => item !== panel)
      : [...pinnedPanels, panel];
    setPinnedPanels(next);
    if (pinned) {
      if (showRightPanel && rightPanel === panel) setOnDemandPanel(panel);
    } else if (onDemandPanel === panel) {
      setOnDemandPanel(null);
    }
  };
  useEffect(() => {
    if (!onDemandPanel) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      const target = event.target as Element | null;
      if (target?.closest('[role="dialog"]')) return;
      if (target?.closest('[role="menu"]')) return;
      event.preventDefault();
      closeOnDemandPanel();
    };
    const onPointer = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (target?.closest('[data-testid="right-panel"]')) return;
      if (target?.closest('[role="menu"]')) return;
      if (target?.closest('[role="dialog"]')) return;
      closeOnDemandPanel();
    };
    document.addEventListener("mousedown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [onDemandPanel, closeOnDemandPanel]);

  // 69.5: persist the panel layout (local cache + account sync), and apply
  // the server's copy once the bootstrap lands. The apply runs once on
  // mount; later writes are this page's own.
  const panelsDoc: PanelsDoc = {
    bottomTab,
    rightPanel,
    showRightPanel,
    watchlistOpen,
    zen,
    pinnedPanels,
  };
  const panelsDocJson = JSON.stringify(panelsDoc);
  const [panelsBootstrapped, setPanelsBootstrapped] = useState(false);
  useEffect(() => {
    if (!panelsBootstrapped) return;
    safeStorage.setItem(PANELS_KEY, panelsDocJson);
    settingsSync.save("panels", panelsDoc);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panelsDocJson, panelsBootstrapped]);
  // 69.8: another device's panel layout arrives as a settings event.
  useEffect(
    () =>
      settingsSync.onSettingsChange((ns) => {
        if (ns !== "panels") return;
        const doc = settingsSync.cached<PanelsDoc>("panels")?.doc;
        if (!doc) return;
        const clean = readPanelsCacheFrom(doc);
        if (clean.bottomTab) setBottomTab(clean.bottomTab);
        if (clean.rightPanel) setRightPanel(clean.rightPanel);
        if (clean.showRightPanel !== undefined) setShowRightPanel(clean.showRightPanel);
        if (clean.watchlistOpen !== undefined) setWatchlistOpen(clean.watchlistOpen);
        if (clean.zen !== undefined) setZen(clean.zen);
        if (clean.pinnedPanels) setPinnedPanels(clean.pinnedPanels);
      }),
    [],
  );
  useEffect(() => {
    let live = true;
    void settingsSync.bootstrap(SETTINGS_BOOTSTRAP).then(() => {
      if (!live) return;
      const doc = settingsSync.cached<PanelsDoc>("panels")?.doc;
      if (!doc) {
        setPanelsBootstrapped(true);
        return;
      }
      const clean = readPanelsCacheFrom(doc);
      if (clean.bottomTab) setBottomTab(clean.bottomTab);
      if (clean.rightPanel) setRightPanel(clean.rightPanel);
      if (clean.showRightPanel !== undefined) setShowRightPanel(clean.showRightPanel);
      if (clean.watchlistOpen !== undefined) setWatchlistOpen(clean.watchlistOpen);
      if (clean.zen !== undefined) setZen(clean.zen);
      if (clean.pinnedPanels) setPinnedPanels(clean.pinnedPanels);
      setPanelsBootstrapped(true);
    });
    return () => {
      live = false;
    };
  }, []);

  // 61.2: one command per panel, registered by the shell so a hidden panel
  // can bring itself back. `run` re-reads the stored prefs, so the closure
  // never goes stale and the effect runs once.
  useEffect(() => {
    const flip = (key: "showHeader" | "showSidePanel" | "showBottomPanel" | "showRiskBar") =>
      updateChartPreferences({ [key]: !getChartPreferencesFromStorage()[key] });
    const commands = [
      { id: "ui.panel.header.toggle", title: "Toggle header", run: () => flip("showHeader") },
      { id: "ui.panel.side.toggle", title: "Toggle side panel", run: () => flip("showSidePanel") },
      {
        id: "ui.panel.bottom.toggle",
        title: "Toggle bottom panel",
        run: () => flip("showBottomPanel"),
      },
      { id: "ui.panel.risk.toggle", title: "Toggle risk bar", run: () => flip("showRiskBar") },
      {
        id: "ui.panel.legend.toggle",
        title: "Toggle price legend",
        run: () =>
          updateChartPreferences({ showOhlcLegend: !getChartPreferencesFromStorage().showOhlcLegend }),
      },
      {
        id: "ui.panel.clock.toggle",
        title: "Toggle clock",
        run: () =>
          updateChartPreferences({ showCountdown: !getChartPreferencesFromStorage().showCountdown }),
      },
      {
        id: "ui.zen",
        title: "Zen mode: chart only",
        defaultKey: "shift+z",
        run: () => setZen((value) => !value),
      },
    ];
    for (const command of commands) registerCommand(command);
    return () => {
      for (const command of commands) unregisterCommand(command.id);
    };
  }, []);

  const alertLog = useAlertLog();
  /** The replay setup/transport panel in the bottom bar, toggled from the top glyph. */
  const [replaySetupOpen, setReplaySetupOpen] = useState(false);

  // ── Vertical resize: chart vs bottom panel ──
  // The panel may be dragged all the way down: only its tab/tool row stays.
  const [bottomPanelHeight, setBottomPanelHeight] = useState(() => {
    const saved = safeStorage.getItem("bottomPanelHeight");
    const parsed = saved ? parseInt(saved, 10) : Number.NaN;
    return Number.isFinite(parsed) ? Math.max(MIN_BOTTOM_PANEL_HEIGHT, parsed) : 220;
  });

  // ── Horizontal resize: chart vs right panel (75.1) ──
  const [orderSize, setOrderSize] = useState(() => ({
    viewer: viewerId,
    width: readOrderPanelWidth(viewerId),
  }));
  const orderPanelWidth =
    orderSize.viewer === viewerId ? orderSize.width : readOrderPanelWidth(viewerId);
  const maxOrderPanelWidth = orderPanelMaxWidth();
  const setOrderPanelWidth = useCallback(
    (next: number | ((current: number) => number)) => {
      setOrderSize((current) => {
        const base = current.viewer === viewerId ? current.width : readOrderPanelWidth(viewerId);
        return {
          viewer: viewerId,
          width: typeof next === "function" ? next(base) : next,
        };
      });
    },
    [viewerId],
  );
  useEffect(() => {
    const onResize = () =>
      setOrderPanelWidth((current) =>
        clampPanelSize(current, MIN_ORDER_PANEL_WIDTH, orderPanelMaxWidth()),
      );
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, [setOrderPanelWidth]);
  const commitOrderPanelWidth = useCallback(
    (next: number) => {
      const clamped = clampPanelSize(next, MIN_ORDER_PANEL_WIDTH, orderPanelMaxWidth());
      setOrderPanelWidth(clamped);
      const prefs = readTraderPrefs(viewerId);
      writeTraderPrefs({ ...prefs, [ORDER_PANEL_WIDTH_PREF]: String(clamped) }, viewerId);
    },
    [setOrderPanelWidth, viewerId],
  );
  const resetOrderPanelWidth = useCallback(
    () => commitOrderPanelWidth(orderPanelDefaultWidth()),
    [commitOrderPanelWidth],
  );

  const ticks = useTradingStore((s) => s.ticks);

  // One prop bag feeds both toolbar rows so the two never drift apart.
  const openNotifications = () => {
    if (mode === "lab") window.dispatchEvent(new Event("oc-lab-open-alerts"));
    else pickPanel("alerts");
  };
  const toolbarProps: ChartToolbarProps = {
    selectedSymbol,
    onOpenSearch: openSearch,
    onOpenNotifications: openNotifications,
    labSidebar:
      mode === "lab"
        ? {
            panels: labLayout.panelOrder.map((id) => ({
              id,
              label: LAB_SIDEBAR_PANELS.find((panel) => panel.id === id)?.label ?? id,
              visible: labLayout.visiblePanels.includes(id),
            })),
            hidden: labLayout.sidebarWidth <= 0,
            onTogglePanel: labLayout.togglePanel,
            onMovePanel: labLayout.movePanel,
            onToggleSidebar: labLayout.toggleSidebar,
          }
        : undefined,
    symbols,
    onSymbolChange: setSelectedSymbol,
    timeframe,
    onTimeframeChange: handleTimeframeChange,
    activeIndicators,
    onToggleIndicator: toggleIndicator,
    onRemoveIndicator: removeIndicator,
    onUpdateIndicatorParams: updateIndicatorParams,
    onUpdateIndicatorPane: updateIndicatorPane,
    showIndicatorMenu,
    onToggleIndicatorMenu: () => setShowIndicatorMenu((v) => !v),
    onOpenIndicatorSettings: setIndicatorSettingsUid,
    drawingTool,
    onDrawingTool: setDrawingTool,
    drawings,
    onClearDrawings: clearDrawings,
    rightPanel,
    onRightPanel: pickPanel,
    showRightPanel,
    onToggleRightPanel: () => {
      setShowRightPanel((v) => !v);
      setOnDemandPanel(null);
    },
    pinnedPanels,
    onTogglePinPanel: (panel) => togglePinPanel(panel as RightPanelTab),
    tick,
    symbolInfo,
    isReplaying,
    replayAccountId: activeAccountId,
    replaySetupOpen,
    onToggleReplaySetup: () => {
      setReplaySetupOpen((open) => !open);
      // The same glyph arms the cut; a second click puts the scissors away.
      toggleReplayArming();
    },
    activePlugins,
    onTogglePlugin: handleTogglePlugin,
    onSetIndicators: setIndicators,
    onSetPlugins: handleSetPlugins,
    magnetMode: chartPrefs.magnetMode,
    onCycleMagnet: cycleMagnetMode,
    stayInDrawingMode: chartPrefs.stayInDrawingMode,
    onToggleStayInDrawingMode: () =>
      updateChartPreferences({ stayInDrawingMode: !chartPrefs.stayInDrawingMode }),
    zen,
    onToggleZen: () => setZen((value) => !value),
  };

  const settingsHub = settingsSection ? (
    <Suspense fallback={null}>
      <SettingsHub
        open
        initialSection={settingsSection}
        onClose={() => setSettingsSection(null)}
        selectedSymbol={selectedSymbol}
        timeframe={timeframe}
        isDark={isDark}
        prefs={chartPrefs}
        activePlugins={activePlugins}
        onTogglePlugin={handleTogglePlugin}
        hasAccount={Boolean(account)}
        journal={{
          symbol: selectedSymbol,
          candles: replayCandles ?? candles ?? [],
          drawings,
          indicators: activeIndicators,
        }}
        onTradingChanged={async () => {
          window.dispatchEvent(new Event("ocd-trading-state-changed"));
        }}
      />
    </Suspense>
  ) : null;

  if (mode === "lab" || mode === "journal") {
    return (
      <div className="flex flex-col h-full overflow-hidden bg-background">
        <UiBridge />
        {!zen && chartPrefs.showHeader && (
          <div className="shrink-0" data-testid="terminal-toolbar">
            <TopBar
              modeSwitcher={modeSwitcher}
              onOpenSearch={openSearch}
              onOpenSettings={setSettingsSection}
              {...workspaceBar}
            >
              <ChartToolbar {...toolbarProps} />
            </TopBar>
          </div>
        )}
        <div className="min-h-0 flex-1 overflow-hidden" data-testid={`workspace-${mode}`}>
          {mode === "lab" ? (
            import.meta.env.VITE_OCD === "1" ? (
              <>
                <Suspense fallback={<PanelSkeleton />}>
                  <LabPanel
                    key={viewerId ?? "anon"}
                    symbol={selectedSymbol}
                    lastBarDate={lastBarDate}
                    historyStartDate={historyStartDate}
                    historyEndDate={historyEndDate}
                    onSelectedChange={setLabAccountId}
                    layout={labLayout}
                    drawingTool={drawingTool}
                    onDrawingTool={setDrawingTool}
                    alerts={collectAlerts(activeIndicators, alertLog, selectedSymbol)}
                    onEditAlert={(row) => {
                      if (row.instanceUid) setEditingAlert({ uid: row.instanceUid, id: row.id });
                    }}
                    onDeleteAlert={(row) => {
                      const instance = activeIndicators.find((i) => i.uid === row.instanceUid);
                      if (!instance) return;
                      updateIndicator(instance.uid, { alerts: withoutAlert(instance, row.id) });
                    }}
                    onUndoAlert={(row) => {
                      const instance = activeIndicators.find((i) => i.uid === row.instanceUid);
                      if (!instance || !row.alert) return;
                      updateIndicator(instance.uid, {
                        alerts: [...(instance.alerts ?? []), row.alert],
                      });
                    }}
                    onOpenAlertSettings={() => window.dispatchEvent(new Event(OPEN_CHART_SETTINGS))}
                    chart={
                      <ChartGrid
                        workspace="lab"
                        defaultSymbol={workspaceSeed}
                        candles={replayCandles ?? candles ?? []}
                        selectedSymbol={selectedSymbol}
                        timeframe={timeframe}
                        isDark={isDark}
                        chromeHidden={false}
                        activeIndicators={activeIndicators}
                        drawingTool={drawingTool}
                        drawings={drawings}
                        onAddDrawing={addDrawing}
                        onUpdateDrawing={updateDrawing}
                        onUpdateDrawings={updateDrawings}
                        onRemoveDrawing={removeDrawing}
                        onRemoveDrawings={removeDrawings}
                        onDrawingComplete={() => setDrawingTool("none")}
                        onDrawingToolSelect={setDrawingTool}
                        onUndoDrawing={undoDrawing}
                        onRedoDrawing={redoDrawing}
                        magnetMode={chartPrefs.magnetMode}
                        stayInDrawingMode={chartPrefs.stayInDrawingMode}
                        positions={[]}
                        orders={[]}
                        tick={replayCandles ? undefined : tick}
                        liveCandle={replayCandles ? undefined : liveCandle}
                        pipDigits={pipDigits}
                        symbolInfo={symbolInfo}
                        replayTradeEvents={replayTradeEvents}
                        isReplaying={isReplaying}
                        activePlugins={activePlugins}
                        onTogglePlugin={handleTogglePlugin}
                        accountEquity={0}
                        accountId={null}
                        labAccountId={labAccountId}
                        labWorkspace
                        showDrawingRail={false}
                        onClearDrawings={clearDrawings}
                        onClearIndicators={handleClearIndicators}
                        onUpdateIndicator={updateIndicator}
                        onRemoveIndicator={removeIndicator}
                        onAddIndicator={addIndicator}
                        onDuplicateIndicator={duplicateIndicator}
                        onReorderIndicator={reorderIndicator}
                        indicatorSettingsUid={indicatorSettingsUid}
                        onOpenIndicatorSettings={setIndicatorSettingsUid}
                        onCloseIndicatorSettings={() => setIndicatorSettingsUid(null)}
                      />
                    }
                  />
                </Suspense>
                <LabPositionTradeController
                  accountId={labAccountId}
                  symbol={selectedSymbol}
                  marketPrice={marketPrice}
                  symbolInfo={symbolInfo}
                  drawings={drawings}
                  onUpdateDrawing={updateDrawing}
                />
              </>
            ) : (
              <p role="status" className="p-3 text-xs text-muted-foreground">
                Lab requires the ocd server.
              </p>
            )
          ) : import.meta.env.VITE_OCD === "1" ? (
            <Suspense fallback={<PanelSkeleton />}>
              <OcdJournalPanel key={viewerId ?? "anon"} />
            </Suspense>
          ) : (
            <div className="h-full overflow-auto">
              <Suspense fallback={<PanelSkeleton />}>
                <TradeJournalPanel
                  entries={journalEntries}
                  isLoading={journalLoading}
                  accountId={activeAccountId}
                  onCreateEntry={
                    createJournal as unknown as (
                      data: Partial<{ notes: string; tags: string[] }> & {
                        notes: string;
                        tags: string[];
                      },
                    ) => void
                  }
                  onUpdateEntry={
                    updateJournal as unknown as (
                      id: string,
                      data: Partial<{ notes: string; tags: string[] }> & {
                        notes: string;
                        tags: string[];
                      },
                    ) => void
                  }
                  onDeleteEntry={deleteJournal}
                />
              </Suspense>
            </div>
          )}
        </div>
        {settingsHub}
      </div>
    );
  }

  return (

    <div className="flex flex-col h-full overflow-hidden bg-background">
      {/* 51.9: relays the `ui_*` MCP tools to this tab. */}
      <UiBridge />
      {/* 61.4 + 70.24 (6): hotkeys, confirmation and unprotected-fill actions. */}
      <TradingOverlays symbol={selectedSymbol} />
      {/* ── Mobile Account Bar (small screens only) ────── */}
      <div className="md:hidden flex items-stretch">
        <div className="min-w-0 flex-1">
        <Suspense fallback={<div className="h-10" />}>
          <MobileAccountBar
            balance={account?.balance ?? 0}
            equity={account?.equity ?? account?.balance ?? 0}
            margin={account?.margin ?? 0}
            pnl={positionPnl}
          />
        </Suspense>
        </div>
        {/* 61.2: below the desktop breakpoint the watchlist is a drawer. */}
        <button
          type="button"
          aria-label="Watchlist"
          onClick={() => setWatchlistOpen(true)}
          className="flex w-10 shrink-0 items-center justify-center border-l border-outline text-muted-foreground hover:text-foreground"
        >
          <ListTree className="icon-md" aria-hidden />
        </button>
      </div>

      {/* ── Top Toolbar: two rows (docs/design/SHELL.md §2-3) ── */}
      {!zen && chartPrefs.showHeader && (
        <div className="shrink-0" data-testid="terminal-toolbar">
          <TopBar
            modeSwitcher={modeSwitcher}
            onOpenSearch={openSearch}
            onOpenSettings={setSettingsSection}
            {...workspaceBar}
          >
            <ChartToolbar {...toolbarProps} />
          </TopBar>
        </div>
      )}

      <Suspense fallback={null}>
        <MarketClosedBanner symbolInfo={symbolInfo} />
      </Suspense>

      {/* ── Main Layout ──────────────────────────────────── */}
      <div className="flex flex-col md:flex-row flex-1 overflow-hidden">
        {/* Chart + Bottom Panel */}
        <div className="flex flex-col flex-1 min-w-0">
          {/* Chart Area */}
          <div className="flex-1 min-h-[200px] relative">
            {/* 61.7: the grid host — one chart by default, 1..16 by command. */}
            <ChartGrid
              workspace={workspaceName}
              candles={replayCandles ?? candles ?? []}
              selectedSymbol={selectedSymbol}
              timeframe={timeframe}
              isDark={isDark}
              chromeHidden={zen}
              activeIndicators={activeIndicators}
              drawingTool={drawingTool}
              drawings={drawings}
              onAddDrawing={addDrawing}
              onUpdateDrawing={updateDrawing}
              onUpdateDrawings={updateDrawings}
              onRemoveDrawing={removeDrawing}
              onRemoveDrawings={removeDrawings}
              onDrawingComplete={() => setDrawingTool("none")}
              onDrawingToolSelect={setDrawingTool}
              onUndoDrawing={undoDrawing}
              onRedoDrawing={redoDrawing}
              magnetMode={chartPrefs.magnetMode}
              stayInDrawingMode={chartPrefs.stayInDrawingMode}
              positions={chartPositions}
              orders={chartOrders}
              tick={replayCandles ? undefined : tick}
              liveCandle={replayCandles ? undefined : liveCandle}
              pipDigits={pipDigits}
              symbolInfo={symbolInfo}
              onModifyPosition={handleChartModifyPosition}
              replayTradeEvents={replayTradeEvents}
              isReplaying={isReplaying}
              activePlugins={activePlugins}
              onTogglePlugin={handleTogglePlugin}
              accountEquity={account?.equity ?? account?.balance ?? 0}
              accountId={activeAccountId}
              onQuickOrder={handleQuickOrder}
              onClearDrawings={clearDrawings}
              onClearIndicators={handleClearIndicators}
              onUpdateIndicator={updateIndicator}
              onRemoveIndicator={removeIndicator}
              onAddIndicator={addIndicator}
              onDuplicateIndicator={duplicateIndicator}
              onReorderIndicator={reorderIndicator}
              indicatorSettingsUid={indicatorSettingsUid}
              onOpenIndicatorSettings={setIndicatorSettingsUid}
              onCloseIndicatorSettings={() => setIndicatorSettingsUid(null)}
            />
          </div>

          {/* Replay transport — one centred line, opened from the top glyph */}
          {REPLAY_ENABLED &&
            activeAccountId != null &&
            (isReplaying || replaySetupOpen) && (
              <Suspense fallback={null}>
                <ReplayTransport accountId={activeAccountId} lastBarDate={lastBarDate} />
              </Suspense>
            )}

          {/* ── Resize Handle ── */}
          {!zen && chartPrefs.showBottomPanel && (
            <PanelResizeHandle
              axis="y"
              label="Resize bottom panel"
              value={bottomPanelHeight}
              min={MIN_BOTTOM_PANEL_HEIGHT}
              max={600}
              onChange={setBottomPanelHeight}
              onCommit={(value) => safeStorage.setItem("bottomPanelHeight", String(value))}
              className="hidden h-1.5 -my-[3px] md:flex"
            />
          )}

          {/* Bottom Panel (Positions / Orders / Journal / Calendar / News) */}
          {!zen && chartPrefs.showBottomPanel && (
          <BottomPanel
            symbol={selectedSymbol}
            tab={bottomTab}
            onTabChange={setBottomTab}
            positions={positions}
            orders={orders}
            accountId={activeAccountId}
            onModifyPosition={setModifyingPosition}
            onModifyOrder={setModifyingOrder}
            onSelectPositionSymbol={setSelectedSymbol}
            onSelectOrderSymbol={setSelectedSymbol}
            height={bottomPanelHeight}
            isFeedConnected={isFeedConnected}
            journalEntries={journalEntries}
            journalLoading={journalLoading}
            onCreateJournal={createJournal}
            onUpdateJournal={updateJournal}
            onDeleteJournal={deleteJournal}
          />
          )}
        </div>

        {/* Right Panel */}
        {showRightPanel && chartPrefs.showSidePanel && !zen && (
          <div
            data-testid="right-panel"
            style={{ width: orderPanelWidth }}
            className="relative hidden w-full shrink-0 flex-col overflow-hidden border-t border-outline bg-card md:flex md:max-h-none md:border-l md:border-t-0"
          >
            <PanelResizeHandle
              axis="x"
              label="Resize order panel"
              value={orderPanelWidth}
              min={MIN_ORDER_PANEL_WIDTH}
              max={maxOrderPanelWidth}
              onChange={setOrderPanelWidth}
              onCommit={commitOrderPanelWidth}
              onReset={resetOrderPanelWidth}
              className="absolute inset-y-0 left-0 w-1.5"
            />
            {rightPanel === "order" && (
              <Suspense fallback={<PanelSkeleton />}>
                <OrderPanel
                  symbol={selectedSymbol}
                  symbolInfo={symbolInfo}
                  tick={tick}
                  accountId={activeAccountId}
                  oneClick={oneClick}
                  onToggleOneClick={toggleOneClick}
                  onConfirmOrder={setConfirmOrder}
                  accountBalance={account?.balance}
                  isFeedConnected={isFeedConnected}
                  soundMuted={soundMuted}
                  onToggleMute={toggleSoundMute}
                  onOrderSuccess={onOrderSuccess}
                />
              </Suspense>
            )}
            {rightPanel === "dom" && (
              <Suspense fallback={<PanelSkeleton />}>
                <DOMPanel symbol={selectedSymbol} tick={tick} />
              </Suspense>
            )}
            {rightPanel === "positions" && (
              <Suspense fallback={<PanelSkeleton />}>
                <PositionsPanel
                  prices={Object.fromEntries(
                    Object.entries(ticks).map(([id, row]) => [id, (row.bid + row.ask) / 2]),
                  )}
                  specs={Object.fromEntries(
                    symbols.map((row) => [
                      row.id,
                      { tickSize: row.tickSize, tickValue: row.tickValue },
                    ]),
                  )}
                  symbol={selectedSymbol}
                  onSelectSymbol={setSelectedSymbol}
                />
              </Suspense>
            )}
            {rightPanel === "watchlist" && (
              <WatchlistPanel
                symbols={symbols}
                ticks={ticks}
                selectedSymbol={selectedSymbol}
                onSelect={setSelectedSymbol}
                oneClick={oneClick}
                accountId={activeAccountId}
                isFeedConnected={isFeedConnected}
              />
            )}
            {rightPanel === "alerts" && (
              <Suspense fallback={<PanelSkeleton />}>
                <AlertsPanel
                  alerts={collectAlerts(activeIndicators, alertLog, selectedSymbol)}
                  onEdit={(row) => {
                    if (row.instanceUid) setEditingAlert({ uid: row.instanceUid, id: row.id });
                  }}
                  onDelete={(row) => {
                    const instance = activeIndicators.find((i) => i.uid === row.instanceUid);
                    if (!instance) return;
                    updateIndicator(instance.uid, { alerts: withoutAlert(instance, row.id) });
                  }}
                  onUndo={(row) => {
                    const instance = activeIndicators.find((i) => i.uid === row.instanceUid);
                    if (!instance || !row.alert) return;
                    updateIndicator(instance.uid, {
                      alerts: [...(instance.alerts ?? []), row.alert],
                    });
                  }}
                  onOpenSettings={() => window.dispatchEvent(new Event(OPEN_CHART_SETTINGS))}
                />
              </Suspense>
            )}
            {rightPanel === "news" && (
              <div className="flex-1 overflow-y-auto p-2 space-y-2">
                <Suspense fallback={<PanelSkeleton />}>
                  <MarketNewsFeed symbol={selectedSymbol} />
                </Suspense>
              </div>
            )}
            {rightPanel === "tv-analysis" && (
              <div className="flex-1 overflow-hidden">
                <Suspense fallback={<PanelSkeleton />}>
                  <TradingViewTechnicalAnalysis
                    symbol={selectedSymbol}
                    theme={isDark ? "dark" : "light"}
                    interval={timeframe}
                    width="100%"
                    height="100%"
                  />
                </Suspense>
              </div>
            )}
            {rightPanel === "calendar" && (
              <div className="flex-1 overflow-y-auto">
                <Suspense fallback={<PanelSkeleton />}>
                  <CalendarPanel symbol={selectedSymbol} />
                </Suspense>
              </div>
            )}
            {rightPanel === "accounts" && (
              <div className="flex-1 overflow-y-auto">
                <Suspense fallback={<PanelSkeleton />}>
                  <AccountsPanel />
                </Suspense>
              </div>
            )}
          </div>
        )}
      </div>

      {/* ── Mobile Trading Panel (small screens only) ──── */}
      <div className="md:hidden">
        {!mobilePanelOpen && (
          <button
            onClick={() => setMobilePanelOpen(true)}
            className="fixed bottom-20 right-4 z-40 bg-primary text-primary-foreground rounded-pill w-14 h-14 flex items-center justify-center shadow-lg active:scale-95 transition-transform"
          >
            <span className="text-2xl font-bold">$</span>
          </button>
        )}
        {mobilePanelOpen && (
          <div className="fixed inset-x-0 bottom-0 z-50 max-h-[70vh] overflow-y-auto bg-card border-t border-outline rounded-t-panel shadow-2xl safe-area-bottom">
            <div className="flex justify-center py-1">
              <button
                onClick={() => setMobilePanelOpen(false)}
                className="w-10 h-1.5 rounded-pill bg-muted-foreground/30"
              />
            </div>
            <Suspense fallback={<PanelSkeleton />}>
              <MobileTradingPanel
              symbol={selectedSymbol}
              bid={tick?.bid}
              ask={tick?.ask}
              alerts={alertLog}
              positions={positions || []}
              onPlaceOrder={(order) => {
                if (!activeAccountId) {
                  toast.warning("No Account", "Select an account before placing orders");
                  return;
                }
                const accountId = activeAccountId;
                if (oneClick) {
                  void submitOrderDirect({
                    ...order,
                    accountId,
                  } as PlaceOrderInput)
                    .then(onOrderSuccess)
                    .catch(() => {
                      // Already reported by submitOrderDirect.
                    });
                  setMobilePanelOpen(false);
                  return;
                }
                setConfirmOrder({
                  ...order,
                  accountId,
                  _submit: () =>
                    submitOrderDirect({
                      ...order,
                      accountId,
                    } as PlaceOrderInput),
                });
                setMobilePanelOpen(false);
              }}
            />
            </Suspense>
          </div>
        )}
      </div>

      {/* ── Watchlist drawer (below the desktop breakpoint) ── */}
      {watchlistOpen && (
        <div
          className="md:hidden fixed inset-0 z-[60] flex flex-col bg-card"
          data-testid="watchlist-drawer"
        >
          <div className="flex items-center justify-between border-b border-outline px-3 py-2">
            <span className="text-sm font-semibold">Watchlist</span>
            <button
              type="button"
              aria-label="Close watchlist"
              onClick={() => setWatchlistOpen(false)}
              className="flex h-8 w-8 items-center justify-center rounded-control text-muted-foreground hover:bg-secondary hover:text-foreground"
            >
              <X className="icon-md" aria-hidden />
            </button>
          </div>
          <div className="min-h-0 flex-1">
            <WatchlistPanel
              symbols={symbols}
              ticks={ticks}
              selectedSymbol={selectedSymbol}
              onSelect={(next) => {
                setSelectedSymbol(next);
                setWatchlistOpen(false);
              }}
              oneClick={oneClick}
              accountId={activeAccountId}
              isFeedConnected={isFeedConnected}
            />
          </div>
        </div>
      )}

      {/* Editing an alert from the panel reuses the legend's dialog. */}
      {(() => {
        if (!editingAlert) return null;
        const instance = activeIndicators.find((i) => i.uid === editingAlert.uid);
        const alert = instance?.alerts?.find((a) => a.id === editingAlert.id);
        if (!instance || !alert) return null;
        return (
          <Suspense fallback={null}>
            <AlertDialog
              instance={instance}
              alert={alert}
              timeframe={timeframe}
              onUpdate={(patch) => updateIndicator(instance.uid, patch)}
              onClose={() => setEditingAlert(null)}
            />
          </Suspense>
        );
      })()}
      {settingsHub}
    </div>
  );
}


import {
  Activity,
  AlignCenter,
  ArrowDownRight,
  ArrowRight,
  ArrowUpDown,
  ArrowUpRight,
  Bell,
  CalendarDays,
  CandlestickChart,
  ChevronDown,
  ChevronUp,
  Circle,
  ClipboardList,
  Clock,
  Crosshair,
  Equal,
  Eye,
  History,
  Info,
  Layers,
  Layers3,
  LayoutGrid,
  LineChart,
  type LucideIcon,
  Magnet,
  Maximize2,
  Minimize2,
  Minus,
  MoreHorizontal,
  Moon,
  MoveUpRight,
  MoveVertical,
  Newspaper,
  PanelRightClose,
  PanelRightOpen,
  Pencil,
  Pin,
  Plus,
  Repeat,
  Ruler,
  SlidersHorizontal,
  Settings2,
  Spline,
  Square,
  Star,
  Trash2,
  TrendingUp,
  Triangle,
  Type,
} from "lucide-react";
import { lazy, Suspense, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useChartPreferences, updateChartPreferences } from "../../hooks/useChartPreferences.ts";
import { listCommands } from "../../lib/commands.ts";
import type { IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import { cn, formatNumber } from "../../lib/utils.ts";
import { onKvChange } from "../../ocd/sync.ts";
import {
  addCustomInterval,
  loadCustomIntervals,
  saveCustomIntervals,
  CUSTOM_INTERVALS_KEY,
} from "./custom-intervals.ts";
import {
  CHART_THEMES,
  type DrawingLine,
  type DrawingTool,
  type IntervalUnit,
  type MagnetMode,
  intervalKey,
  intervalMenu,
  REPLAY_ENABLED,
  type Timeframe,
} from "./constants.ts";
import { loadFavorites, saveFavorites, toggleFavorite } from "./timeframe-favorites.ts";
import { loadRecentTimeframes, recordRecentTimeframe } from "./timeframe-favorites.ts";
import { MenuButton, ToolbarDropdown } from "./toolbar-menu.tsx";
import { OPEN_CHART_SETTINGS } from "./settings-event.ts";
import { getPipDigits, spreadInPips, tickSizeDecimals } from "./utils.ts";
import type { LabSidebarPanelId } from "./lab-layout.ts";

// Menus, the picker and the snapshots are opened from the toolbar; keeping
// them out of the entry chunk is 47.1, the toolbar itself stays eager.
const ChartTemplatesMenu = lazy(() =>
  import("./ChartTemplatesMenu.tsx").then((module) => ({ default: module.ChartTemplatesMenu })),
);
const ChartSnapshotMenu = lazy(() =>
  import("./ChartSnapshotMenu.tsx").then((module) => ({ default: module.ChartSnapshotMenu })),
);
const IndicatorMenu = lazy(() =>
  import("./IndicatorMenu.tsx").then((module) => ({ default: module.IndicatorMenu })),
);

export type ToolbarPanel =
  | "order"
  | "dom"
  | "positions"
  | "watchlist"
  | "alerts"
  | "news"
  | "tv-analysis"
  | "calendar"
  | "accounts";

export interface ChartToolbarProps {
  selectedSymbol: string;
  symbols: Array<{
    id?: string;
    name: string;
    displayName?: string | null;
    assetClass?: string;
    baseCurrency?: string;
    quoteCurrency?: string;
    category?: string;
    source?: string;
    market?: string;
    isActive?: boolean;
  }>;
  onSymbolChange: (s: string) => void;
  timeframe: Timeframe;
  onTimeframeChange: (tf: Timeframe) => void;
  activeIndicators: IndicatorInstance[];
  onToggleIndicator: (type: IndicatorType) => void;
  onRemoveIndicator: (uid: string) => void;
  onUpdateIndicatorParams: (uid: string, patch: Record<string, number>) => void;
  onUpdateIndicatorPane: (uid: string, pane: "above" | "below") => void;
  showIndicatorMenu?: boolean;
  onToggleIndicatorMenu?: () => void;
  drawingTool: DrawingTool;
  onDrawingTool: (t: DrawingTool) => void;
  drawings: DrawingLine[];
  onClearDrawings: () => void;
  rightPanel: string;
  onRightPanel: (p: ToolbarPanel) => void;
  showRightPanel: boolean;
  onToggleRightPanel: () => void;
  pinnedPanels?: string[];
  onTogglePinPanel?: (panel: ToolbarPanel) => void;
  tick?: { bid: number; ask: number; timestamp: number };
  symbolInfo?: {
    tickSize?: number;
    pipSize?: number;
    lotSize?: number;
    minLot?: number;
    maxLot?: number;
    lotStep?: number;
    contractSize?: number;
    marginPercent?: number;
    commission?: number;
  };
  isReplaying?: boolean;
  replayAccountId?: string | null;
  replaySetupOpen?: boolean;
  onToggleReplaySetup?: () => void;
  activePlugins?: string[];
  onTogglePlugin?: (id: string) => void;
  onSetIndicators?: (indicators: IndicatorInstance[]) => void;
  onSetPlugins?: (ids: string[]) => void;
  magnetMode?: MagnetMode;
  onCycleMagnet?: () => void;
  stayInDrawingMode?: boolean;
  onToggleStayInDrawingMode?: () => void;
  zen?: boolean;
  onToggleZen?: () => void;
  onOpenIndicatorSettings?: (uid: string) => void;
  onOpenSearch?: () => void;
  onOpenNotifications?: () => void;
  /** 81.1: the Lab's configurable sidebar panels and hide/show action. */
  labSidebar?: {
    panels: Array<{ id: LabSidebarPanelId; label: string; visible: boolean }>;
    hidden: boolean;
    onTogglePanel: (id: LabSidebarPanelId) => void;
    onMovePanel: (id: LabSidebarPanelId, direction: -1 | 1) => void;
    onToggleSidebar: () => void;
  };
}
const DRAWING_TOOLS = [
  { tool: "horizontal" as const, icon: Minus, label: "Horizontal Line", shortcut: "Alt+H" },
  { tool: "trendline" as const, icon: TrendingUp, label: "Trendline", shortcut: "Alt+T" },
  { tool: "fibonacci" as const, icon: Layers, label: "Fibonacci", shortcut: "Alt+F" },
  { tool: "rectangle" as const, icon: Square, label: "Rectangle", shortcut: "Alt+R" },
  { tool: "ray" as const, icon: MoveUpRight, label: "Ray", shortcut: "" },
  { tool: "extended" as const, icon: Spline, label: "Extended Line", shortcut: "" },
  { tool: "vertical" as const, icon: MoveVertical, label: "Vertical Line", shortcut: "" },
  { tool: "channel" as const, icon: Equal, label: "Parallel Channel", shortcut: "" },
  { tool: "fibextension" as const, icon: Layers3, label: "Fib Extension", shortcut: "" },
  { tool: "ellipse" as const, icon: Circle, label: "Ellipse", shortcut: "" },
  { tool: "arrow" as const, icon: ArrowRight, label: "Arrow", shortcut: "" },
  { tool: "triangle" as const, icon: Triangle, label: "Triangle", shortcut: "" },
  { tool: "text" as const, icon: Type, label: "Text", shortcut: "" },
  { tool: "long-position" as const, icon: ArrowUpRight, label: "Long Position", shortcut: "" },
  { tool: "short-position" as const, icon: ArrowDownRight, label: "Short Position", shortcut: "" },
  { tool: "measure" as const, icon: Ruler, label: "Measure", shortcut: "Alt+M" },
] satisfies Array<{ tool: DrawingTool; icon: LucideIcon; label: string; shortcut: string }>;
const CHART_PLUGIN_ITEMS = [
  { id: "crosshair", icon: Crosshair, label: "Crosshair Highlight" },
  { id: "session", icon: Clock, label: "Session Highlighting" },
  { id: "session-breaks", icon: CalendarDays, label: "Session Breaks" },
  { id: "bands", icon: AlignCenter, label: "Bands Indicator" },
  { id: "tooltip", icon: Info, label: "OHLCV Tooltip" },
  { id: "delta-tooltip", icon: Activity, label: "Delta Tooltip" },
] satisfies Array<{ id: string; icon: LucideIcon; label: string }>;

const CHART_TYPES: Array<{ id: string; label: string; icon: LucideIcon }> = [
  { id: "candlestick", label: "Candlestick", icon: CandlestickChart },
  { id: "line", label: "Line", icon: LineChart },
  { id: "area", label: "Area", icon: TrendingUp },
  { id: "renko", label: "Renko", icon: Square },
];

interface SidebarItem {
  key: string;
  label: string;
  icon: LucideIcon;
  shortcut?: string;
  panel?: ToolbarPanel;
  active?: boolean;
  onSelect: () => void;
}

function useNarrowToolbar(): boolean {
  const [narrow, setNarrow] = useState(
    () => typeof window !== "undefined" && window.innerWidth < 1024,
  );
  useEffect(() => {
    const onResize = () => setNarrow(window.innerWidth < 1024);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  return narrow;
}

function runCommand(id: string): void {
  const command = listCommands().find((entry) => entry.id === id);
  if (command && (!command.enabled || command.enabled())) command.run();
}

export function ChartToolbar({
  selectedSymbol,
  timeframe,
  onTimeframeChange,
  tick,
  symbolInfo,
  isReplaying = false,
  replayAccountId,
  replaySetupOpen = false,
  onToggleReplaySetup,
  activeIndicators,
  onToggleIndicator,
  onRemoveIndicator,
  onUpdateIndicatorPane,
  onOpenIndicatorSettings,
  drawingTool,
  onDrawingTool,
  drawings,
  onClearDrawings,
  rightPanel,
  onRightPanel,
  showRightPanel,
  onToggleRightPanel,
  pinnedPanels = [],
  onTogglePinPanel,
  activePlugins = [],
  onTogglePlugin,
  onSetIndicators,
  onSetPlugins,
  magnetMode = "none",
  onCycleMagnet,
  stayInDrawingMode = false,
  onToggleStayInDrawingMode,
  zen = false,
  onToggleZen,
  onOpenSearch,
  onOpenNotifications,
  labSidebar,
}: ChartToolbarProps) {
  const [favorites, setFavorites] = useState<Timeframe[]>(loadFavorites);
  const [recent, setRecent] = useState<Timeframe[]>(loadRecentTimeframes);
  const [fullscreen, setFullscreen] = useState(
    () => typeof document !== "undefined" && Boolean(document.fullscreenElement),
  );
  const { showBidAsk, themeId, chartType } = useChartPreferences();
  const narrow = useNarrowToolbar();
  useEffect(
    () =>
      onKvChange((key) => {
        if (key === "oc_favorite_timeframes") setFavorites(loadFavorites());
      }),
    [],
  );
  useEffect(() => {
    const onChange = () => setFullscreen(Boolean(document.fullscreenElement));
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);
  const applyFavorites = (next: Timeframe[]) => {
    setFavorites(next);
    saveFavorites(next);
  };
  const selectTimeframe = (tf: Timeframe) => {
    setRecent(recordRecentTimeframe(tf));
    onTimeframeChange(tf);
  };
  const spread = tick
    ? spreadInPips(tick.bid, tick.ask, getPipDigits(symbolInfo, selectedSymbol)).toFixed(1)
    : "--";
  const pickPanel = (panel: ToolbarPanel) => {
    onRightPanel(panel);
  };
  const toggleFullscreen = () => {
    if (typeof document === "undefined") return;
    if (document.fullscreenElement) void document.exitFullscreen?.();
    else void document.documentElement.requestFullscreen?.();
  };
  const cycleTheme = () => {
    const ids = Object.keys(CHART_THEMES);
    const index = ids.indexOf(themeId);
    updateChartPreferences({ themeId: ids[index < 0 ? 0 : (index + 1) % ids.length] ?? "" });
  };
  const indicatorPanel = () => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Indicators
      </p>
      <Suspense fallback={null}>
        <IndicatorMenu
          inline
          instances={activeIndicators}
          onToggle={onToggleIndicator}
          onRemove={onRemoveIndicator}
          onUpdatePane={onUpdateIndicatorPane}
          onOpenSettings={onOpenIndicatorSettings}
          onSetIndicators={onSetIndicators}
        />
      </Suspense>
      {onSetIndicators && onSetPlugins && (
        <div className="mt-1 border-t border-outline pt-1">
          <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
            Templates
          </p>
          <Suspense fallback={null}>
            <ChartTemplatesMenu
              activeIndicators={activeIndicators}
              onSetIndicators={onSetIndicators}
              activePlugins={activePlugins}
              onSetPlugins={onSetPlugins}
              placement="down"
            />
          </Suspense>
        </div>
      )}
    </>
  );
  const drawingPanel = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Drawing Tools
      </p>
      {DRAWING_TOOLS.map(({ tool, icon, label, shortcut }) => (
        <MenuButton
          key={tool}
          icon={icon}
          label={label}
          shortcut={shortcut}
          active={drawingTool === tool}
          onClick={() => {
            onDrawingTool(drawingTool === tool ? "none" : tool);
            close();
          }}
        />
      ))}
      <div className="my-1 border-t border-outline" />
      <MenuButton
        icon={Magnet}
        label={magnetMode === "strong" ? "Magnet: strong" : magnetMode === "weak" ? "Magnet: weak" : "Magnet: off"}
        shortcut="M"
        active={magnetMode !== "none"}
        onClick={() => onCycleMagnet?.()}
      />
      <MenuButton
        icon={Repeat}
        label="Stay in drawing mode"
        shortcut="D"
        active={stayInDrawingMode}
        onClick={() => onToggleStayInDrawingMode?.()}
      />
      {drawings.length > 0 && (
        <MenuButton
          icon={Trash2}
          label="Clear All"
          shortcut="Del"
          onClick={() => {
            onClearDrawings();
            close();
          }}
        />
      )}
      <div className="my-1 border-t border-outline" />
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Chart Plugins
      </p>
      {CHART_PLUGIN_ITEMS.map(({ id, icon, label }) => (
        <MenuButton
          key={id}
          icon={icon}
          label={label}
          shortcut="P"
          active={activePlugins.includes(id)}
          onClick={() => onTogglePlugin?.(id)}
        />
      ))}
    </>
  );
  const replayPanel = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Replay
      </p>
      {REPLAY_ENABLED && replayAccountId != null && (
        <button
          type="button"
          role="menuitem"
          aria-label="Replay"
          aria-pressed={replaySetupOpen || isReplaying}
          title="Replay Mode"
          onClick={() => {
            onToggleReplaySetup?.();
            close();
          }}
          className={cn(
            "flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs hover:bg-secondary",
            isReplaying ? "bg-primary/15 text-primary" : "text-foreground",
          )}
        >
          <History className="icon-sm" />
          <span className="flex-1">Replay</span>
          <span className="text-[10px] text-muted-foreground/70">R</span>
        </button>
      )}
      <p className="px-3 py-1 text-[10px] text-muted-foreground">
        Start, date, step and play live on the replay transport.
      </p>
    </>
  );
  const sidebarSections: Array<{ title: string; items: SidebarItem[] }> = [
    {
      title: "Tools",
      items: REPLAY_ENABLED
        ? [
            {
              key: "replay",
              label: "Replay",
              icon: History,
              shortcut: "R",
              active: replaySetupOpen || isReplaying,
              onSelect: () => onToggleReplaySetup?.(),
            } satisfies SidebarItem,
          ]
        : [],
    },
    {
      title: "Lists",
      items: [
        {
          key: "watchlist",
          label: "Watchlist",
          icon: Star,
          shortcut: "Alt+L",
          panel: "watchlist",
          active: showRightPanel && rightPanel === "watchlist",
          onSelect: () => pickPanel("watchlist"),
        },
      ],
    },
    {
      title: "News",
      items: [
        {
          key: "news",
          label: "News",
          icon: Newspaper,
          shortcut: "Alt+N",
          panel: "news",
          active: showRightPanel && rightPanel === "news",
          onSelect: () => pickPanel("news"),
        },
        {
          key: "calendar",
          label: "Calendar",
          icon: CalendarDays,
          shortcut: "Alt+C",
          panel: "calendar",
          active: showRightPanel && rightPanel === "calendar",
          onSelect: () => pickPanel("calendar"),
        },
      ],
    },
    {
      title: "Yours",
      items: [
        {
          key: "alerts",
          label: "Alerts",
          icon: Bell,
          shortcut: "Alt+Shift+A",
          panel: "alerts",
          active: showRightPanel && rightPanel === "alerts",
          onSelect: () => pickPanel("alerts"),
        },
        {
          key: "objects",
          label: "Objects",
          icon: Layers3,
          shortcut: "Alt+Shift+O",
          onSelect: () => window.dispatchEvent(new Event("oc-open-object-tree")),
        },
      ],
    },
    {
      title: "Trading",
      items: [
        {
          key: "order",
          label: "Orders panel",
          icon: ArrowUpDown,
          shortcut: "Alt+O",
          panel: "order",
          active: showRightPanel && rightPanel === "order",
          onSelect: () => pickPanel("order"),
        },
        {
          key: "positions",
          label: "Positions",
          icon: ClipboardList,
          shortcut: "Alt+P",
          panel: "positions",
          active: showRightPanel && rightPanel === "positions",
          onSelect: () => pickPanel("positions"),
        },
        {
          key: "accounts",
          label: "Accounts",
          icon: Layers,
          shortcut: "Alt+A",
          panel: "accounts",
          active: showRightPanel && rightPanel === "accounts",
          onSelect: () => pickPanel("accounts"),
        },
        {
          key: "dom",
          label: "Depth of Market",
          icon: Activity,
          shortcut: "Alt+D",
          panel: "dom",
          active: showRightPanel && rightPanel === "dom",
          onSelect: () => pickPanel("dom"),
        },
        {
          key: "tv-analysis",
          label: "TradingView Analysis",
          icon: TrendingUp,
          shortcut: "",
          panel: "tv-analysis",
          active: showRightPanel && rightPanel === "tv-analysis",
          onSelect: () => pickPanel("tv-analysis"),
        },
      ],
    },
  ];
  const sidebarPanel = (close: () => void) => {
    if (labSidebar) {
      return (
        <>
          <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
            Sidebar panels
          </p>
          {labSidebar.panels.map((item, index) => (
            <div key={item.id} className="flex items-center">
              <button
                type="button"
                role="menuitemcheckbox"
                aria-checked={item.visible}
                aria-label={item.label}
                onClick={() => labSidebar.onTogglePanel(item.id)}
                className="flex min-w-0 flex-1 items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary"
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-control border border-outline text-[9px]",
                    item.visible && "border-outline bg-primary/15 text-primary",
                  )}
                >
                  {item.visible ? "✓" : ""}
                </span>
                <span className="flex-1 truncate">{item.label}</span>
              </button>
              <button
                type="button"
                aria-label={`Move ${item.label} up`}
                title={`Move ${item.label} up`}
                disabled={index === 0}
                onClick={(event) => {
                  event.stopPropagation();
                  labSidebar.onMovePanel(item.id, -1);
                }}
                className="flex h-6 w-5 shrink-0 items-center justify-center rounded-control text-muted-foreground hover:bg-secondary disabled:opacity-30"
              >
                <ChevronUp className="icon-xs" aria-hidden="true" />
              </button>
              <button
                type="button"
                aria-label={`Move ${item.label} down`}
                title={`Move ${item.label} down`}
                disabled={index === labSidebar.panels.length - 1}
                onClick={(event) => {
                  event.stopPropagation();
                  labSidebar.onMovePanel(item.id, 1);
                }}
                className="mr-1 flex h-6 w-5 shrink-0 items-center justify-center rounded-control text-muted-foreground hover:bg-secondary disabled:opacity-30"
              >
                <ChevronDown className="icon-xs" aria-hidden="true" />
              </button>
            </div>
          ))}
          <div className="my-1 border-t border-outline" />
          <MenuButton
            icon={PanelRightClose}
            label={labSidebar.hidden ? "Show sidebar" : "Hide sidebar"}
            onClick={() => {
              labSidebar.onToggleSidebar();
              close();
            }}
          />
        </>
      );
    }
    return (
    <>
      {sidebarSections.map((section) =>
        section.items.length === 0 ? null : (
          <div key={section.title}>
            <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              {section.title}
            </p>
            {section.items.map((item) => {
              const Icon = item.icon;
              const pinned = Boolean(item.panel && pinnedPanels.includes(item.panel));
              return (
            <div key={item.key} className="flex items-center">
                  <button
                    type="button"
                    role="menuitem"
                    aria-label={item.label}
                    aria-current={item.active ? "true" : undefined}
                    onClick={() => {
                      item.onSelect();
                      close();
                    }}
                    className={cn(
                      "flex min-w-0 flex-1 items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary",
                      item.active && "bg-primary/15 text-primary",
                    )}
                  >
                    <Icon className="icon-sm shrink-0" aria-hidden="true" />
                    <span className="flex-1 truncate">{item.label}</span>
                    {item.shortcut && (
                      <span className="text-[10px] tabular-nums text-muted-foreground/70">
                        {item.shortcut}
                      </span>
                    )}
                  </button>
                  {item.panel && (
                    <button
                      type="button"
                      aria-label={pinned ? `Unpin ${item.label}` : `Pin ${item.label}`}
                      title={pinned ? `Unpin ${item.label}` : `Pin ${item.label}`}
                      aria-pressed={pinned}
                      onClick={(event) => {
                        event.stopPropagation();
                        onTogglePinPanel?.(item.panel!);
                      }}
                      className={cn(
                        "mr-1 flex h-6 w-6 shrink-0 items-center justify-center rounded-control transition-colors hover:bg-secondary",
                        pinned ? "text-primary" : "text-muted-foreground",
                      )}
                    >
                      <Pin
                        className="icon-xs"
                        fill={pinned ? "currentColor" : "none"}
                        aria-hidden="true"
                      />
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        ),
      )}
    </>
    );
  };
  const layoutPanel = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Layout grid
      </p>
      {[1, 2, 4, 6, 9, 16].map((count) => (
        <MenuButton
          key={count}
          icon={LayoutGrid}
          label={`${count} ${count === 1 ? "chart" : "charts"}`}
          onClick={() => {
            runCommand(`chart.layout.${count}`);
            close();
          }}
        />
      ))}
      <div className="my-1 border-t border-outline" />
      <MenuButton
        icon={showRightPanel ? PanelRightClose : PanelRightOpen}
        label={showRightPanel ? "Hide side panel" : "Show side panel"}
        shortcut="Alt+B"
        onClick={() => {
          onToggleRightPanel();
          close();
        }}
      />
      <MenuButton
        icon={Eye}
        label="Zen"
        shortcut="Shift+Z"
        active={zen}
        onClick={() => {
          onToggleZen?.();
          close();
        }}
      />
      <MenuButton
        icon={fullscreen ? Minimize2 : Maximize2}
        label={fullscreen ? "Exit fullscreen" : "Fullscreen"}
        shortcut="F11"
        onClick={toggleFullscreen}
      />
      <MenuButton icon={Moon} label="Theme" shortcut="Alt+Shift+T" onClick={cycleTheme} />
      <div className="my-1 border-t border-outline" />
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Screenshot
      </p>
      <div className="px-2 py-1">
        <Suspense fallback={null}>
          <ChartSnapshotMenu symbol={selectedSymbol} timeframe={timeframe} />
        </Suspense>
      </div>
    </>
  );
  const chartTypeMenu = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Chart type
      </p>
      {CHART_TYPES.map(({ id, label, icon }) => (
        <MenuButton
          key={id}
          icon={icon}
          label={label}
          active={(chartType || "candlestick") === id}
          onClick={() => {
            updateChartPreferences({ chartType: id === "candlestick" ? "" : id });
            close();
          }}
        />
      ))}
    </>
  );
  return (
    <>
      <div className="relative shrink-0">
        <button
          type="button"
          onClick={() => {
            if (onOpenSearch) onOpenSearch();
            else window.dispatchEvent(new Event("oc:open-search"));
          }}
          className="flex items-center gap-1.5 rounded-control px-2 py-1 text-sm font-bold tracking-tight hover:bg-secondary"
          title="Symbol"
        >
          {selectedSymbol}
          <span aria-hidden="true" className="text-[10px] opacity-60">▾</span>
        </button>
      </div>
      {tick && showBidAsk && (
        <div className="flex shrink-0 items-center gap-1 border-l border-r border-outline px-1.5 md:gap-1.5 md:px-2">
          <span className="inline-flex items-center gap-1 rounded-control bg-buy/15 px-1 py-0.5 font-mono text-[12px] font-bold tabular-nums tracking-tight text-buy md:px-1.5 md:text-[13px]">
            {formatNumber(tick.bid, symbolInfo?.tickSize ? tickSizeDecimals(symbolInfo.tickSize) || 2 : 5)}
          </span>
          <span className="text-xs font-medium text-muted-foreground">/</span>
          <span className="inline-flex items-center gap-1 rounded-control bg-sell/15 px-1 py-0.5 font-mono text-[12px] font-bold tabular-nums tracking-tight text-sell md:px-1.5 md:text-[13px]">
            {formatNumber(tick.ask, symbolInfo?.tickSize ? tickSizeDecimals(symbolInfo.tickSize) || 2 : 5)}
          </span>
          <span className="ml-0.5 hidden text-xs font-medium text-muted-foreground md:inline">
            Sprd: {spread}
          </span>
        </div>
      )}
      <TimeframeDropdown
        timeframe={timeframe}
        favorites={favorites}
        onSelect={selectTimeframe}
        onToggleFavorite={(tf) => applyFavorites(toggleFavorite(favorites, tf))}
      />
      <div className="flex min-w-0 items-center gap-0.5 overflow-x-auto no-scrollbar">
        {recent.map((tf) => (
          <button
            key={tf}
            onClick={() => selectTimeframe(tf)}
            title={`Switch to ${tf}`}
            className={cn(
              "shrink-0 rounded-control px-2 py-1 text-xs font-medium transition-all",
              tf === timeframe
                ? "bg-primary text-primary-foreground shadow-sm"
                : "text-muted-foreground hover:bg-secondary/80 hover:text-foreground",
            )}
          >
            {tf}
          </button>
        ))}
      </div>
      <ToolbarDropdown
        label="Chart type"
        menuLabel="Chart type"
        icon={CandlestickChart}
        iconOnly
      >
        {(close) => chartTypeMenu(close)}
      </ToolbarDropdown>
      <div className="mx-1 h-4 shrink-0 border-l border-outline" />
      <ToolbarDropdown
        label="Indicators"
        icon={LineChart}
        iconOnly
        indicatorCount={activeIndicators.length}
        badge={
          activeIndicators.length > 0 ? (
            <span className="rounded-pill bg-primary px-1 text-[9px] text-primary-foreground">
              {activeIndicators.length}
            </span>
          ) : null
        }
      >
        {() => indicatorPanel()}
      </ToolbarDropdown>
      <ToolbarDropdown label="Drawing" icon={Pencil} iconOnly>
        {(close) => drawingPanel(close)}
      </ToolbarDropdown>
      {!narrow && (
        <>
          <ToolbarDropdown label="Replay" icon={History} iconOnly>
            {(close) => replayPanel(close)}
          </ToolbarDropdown>
          <button
            type="button"
            aria-label="Alerts"
            title="Alerts"
            onClick={() => onOpenNotifications?.()}
            className="flex min-h-7 items-center justify-center rounded-control px-1.5 py-1 text-muted-foreground transition-colors hover:bg-secondary/80 hover:text-foreground"
          >
            <Bell className="icon-sm" aria-hidden="true" />
          </button>
          <button
            type="button"
            aria-label="Chart settings"
            title="Chart settings"
            onClick={() => window.dispatchEvent(new Event(OPEN_CHART_SETTINGS))}
            className="flex min-h-7 items-center justify-center rounded-control px-1.5 py-1 text-muted-foreground transition-colors hover:bg-secondary/80 hover:text-foreground"
          >
            <Settings2 className="icon-sm" aria-hidden="true" />
          </button>
          <ToolbarDropdown
            label="Layout and view"
            menuLabel="Layout and view"
            icon={SlidersHorizontal}
            iconOnly
            align="right"
          >
            {(close) => layoutPanel(close)}
          </ToolbarDropdown>
        </>
      )}
      {narrow && (
        <ToolbarDropdown label="More actions" icon={MoreHorizontal} iconOnly align="right">
          {(close) => (
            <>
              {replayPanel(close)}
              <div className="my-1 border-t border-outline" />
              {layoutPanel(close)}
            </>
          )}
        </ToolbarDropdown>
      )}
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <ToolbarDropdown label="Sidebar" icon={PanelRightOpen} align="right">
          {(close) => sidebarPanel(close)}
        </ToolbarDropdown>
      </div>
    </>
  );
}
function TimeframeDropdown({
  timeframe,
  favorites,
  onSelect,
  onToggleFavorite,
}: {
  timeframe: Timeframe;
  favorites: readonly Timeframe[];
  onSelect: (tf: Timeframe) => void;
  onToggleFavorite: (tf: Timeframe) => void;
}) {
  const [open, setOpen] = useState(false);
  const [customs, setCustoms] = useState<Timeframe[]>(loadCustomIntervals);
  const [draftStep, setDraftStep] = useState("1");
  const [draftUnit, setDraftUnit] = useState<IntervalUnit>("min");
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const focusOnOpen = useRef(false);
  const menu = useMemo(() => intervalMenu(customs), [customs]);
  useEffect(() => {
    if (!open) return;
    if (focusOnOpen.current) {
      focusOnOpen.current = false;
      menuRef.current?.querySelector<HTMLElement>("button")?.focus();
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      setOpen(false);
      triggerRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open]);
  const moveFocus = (event: ReactKeyboardEvent, direction: 1 | -1 | "first" | "last") => {
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled])',
      ) ?? [],
    );
    if (items.length === 0) return;
    event.preventDefault();
    const active = items.indexOf(document.activeElement as HTMLElement);
    const next =
      direction === "first"
        ? 0
        : direction === "last"
          ? items.length - 1
          : direction === 1
            ? active < 0
              ? 0
              : (active + 1) % items.length
            : active <= 0
              ? items.length - 1
              : active - 1;
    items[next]?.focus();
  };
  useEffect(
    () =>
      onKvChange((key) => {
        if (key === CUSTOM_INTERVALS_KEY) setCustoms(loadCustomIntervals());
      }),
    [],
  );
  const draftValue = Number(draftStep);
  const draftKey =
    Number.isInteger(draftValue) && draftValue >= 1 ? intervalKey(draftValue, draftUnit) : null;
  const addDraft = () => {
    if (!draftKey) return;
    const next = addCustomInterval(customs, draftKey);
    if (next.length === customs.length) return;
    saveCustomIntervals(next);
    setCustoms(next);
  };
  return (
    <div className="relative ml-1 shrink-0">
      <button
        ref={triggerRef}
        onClick={() => setOpen((value) => !value)}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            if (open) moveFocus(event, event.key === "ArrowDown" ? "first" : "last");
            else {
              focusOnOpen.current = true;
              setOpen(true);
            }
          }
        }}
        aria-haspopup="menu"
        aria-expanded={open}
        title="Chart interval"
        aria-label="Chart interval"
        className={cn(
          "flex items-center gap-1 rounded-control px-2 py-1 text-xs font-medium transition-colors",
          open ? "bg-secondary text-foreground" : "hover:bg-secondary/80 text-muted-foreground hover:text-foreground",
        )}
      >
        {timeframe}
        <span className={cn("text-[10px] transition-transform", open && "rotate-180")}>▾</span>
      </button>
      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div
            ref={menuRef}
            role="menu"
            aria-label="Timeframe"
            onKeyDown={(event) => {
              if (event.key === "ArrowDown") moveFocus(event, 1);
              else if (event.key === "ArrowUp") moveFocus(event, -1);
              else if (event.key === "Home") moveFocus(event, "first");
              else if (event.key === "End") moveFocus(event, "last");
            }}
            className="absolute left-0 top-full z-50 mt-1 max-h-[70vh] w-56 overflow-y-auto rounded-panel border border-outline bg-card/95 py-1 shadow-2xl backdrop-blur-xl"
          >
            <div className="px-3 py-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Interval
            </div>
            {menu.map((meta, index) => {
              const favorited = favorites.includes(meta.tf);
              const newUnit = index === 0 || menu[index - 1]!.unit !== meta.unit;
              return (
                <div key={meta.tf}>
                  {newUnit && (
                    <div className="mt-1 border-t border-outline px-3 pb-1 pt-1.5 text-[9px] font-semibold uppercase tracking-wider text-muted-foreground/70">
                      {meta.unit === "tick" ? "ticks" : `${meta.unit}s`}
                    </div>
                  )}
                  <div className="group flex items-center">
                    <button
                      onClick={() => {
                        onSelect(meta.tf);
                        setOpen(false);
                      }}
                      title={meta.label}
                      className={cn(
                        "min-w-0 flex-1 truncate px-3 py-1.5 text-left text-xs hover:bg-secondary",
                        meta.tf === timeframe ? "font-medium text-foreground" : "text-muted-foreground",
                      )}
                    >
                      {meta.label}
                    </button>
                    <button
                      type="button"
                      title={favorited ? "Remove from favourites" : "Add to favourites"}
                      aria-label={favorited ? "Remove from favourites" : "Add to favourites"}
                      aria-pressed={favorited}
                      onClick={() => onToggleFavorite(meta.tf)}
                      className="px-2 py-1.5 text-muted-foreground hover:text-foreground"
                    >
                      <Star
                        className={cn(
                          "icon-sm transition-colors",
                          favorited ? "fill-primary text-primary" : "text-muted-foreground group-hover:text-primary",
                        )}
                      />
                    </button>
                  </div>
                </div>
              );
            })}
            <div className="mt-1 flex items-center gap-1 border-t border-outline px-2 pb-1.5 pt-2">
              <input
                type="number"
                min={1}
                step={1}
                value={draftStep}
                onChange={(event) => setDraftStep(event.target.value)}
                aria-label="Custom interval size"
                className="w-16 rounded-control border border-outline bg-secondary px-1 py-1 text-xs text-foreground"
              />
              <select
                value={draftUnit}
                onChange={(event) => setDraftUnit(event.target.value as IntervalUnit)}
                aria-label="Custom interval unit"
                className="flex-1 rounded-control border border-outline bg-secondary px-1 py-1 text-xs text-foreground"
              >
                {(["tick", "sec", "min", "hour", "day", "week", "month", "year"] as const).map((unit) => (
                  <option key={unit} value={unit}>
                    {unit === "tick" ? "ticks" : `${unit}s`}
                  </option>
                ))}
              </select>
              <button
                type="button"
                onClick={addDraft}
                disabled={draftKey == null}
                title="Add this interval"
                aria-label="Add this interval"
                className="rounded-control border border-outline px-1.5 py-1 text-muted-foreground hover:bg-secondary hover:text-foreground disabled:opacity-40"
              >
                <Plus className="icon-sm" />
              </button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

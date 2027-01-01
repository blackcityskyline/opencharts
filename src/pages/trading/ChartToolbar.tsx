import {
  Activity,
  AlignCenter,
  ArrowDownRight,
  ArrowRight,
  ArrowUpDown,
  ArrowUpRight,
  Bell,
  CalendarDays,
  Circle,
  ClipboardList,
  Clock,
  Crosshair,
  Equal,
  Eye,
  Gauge,
  History,
  Info,
  Layers,
  Layers3,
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
  Plus,
  Repeat,
  Ruler,
  SlidersHorizontal,
  Spline,
  Square,
  Star,
  Trash2,
  TrendingUp,
  Triangle,
  Type,
} from "lucide-react";
import { lazy, Suspense, useEffect, useMemo, useState, type ReactNode } from "react";
import { useChartPreferences, updateChartPreferences } from "../../hooks/useChartPreferences.ts";
import type { IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import { cn, formatNumber } from "../../lib/utils.ts";
import { onKvChange } from "../../ocd/sync.ts";
import { addCustomInterval, loadCustomIntervals, saveCustomIntervals, CUSTOM_INTERVALS_KEY } from "./custom-intervals.ts";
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
import {
  FAVORITES_KEY,
  loadFavorites,
  saveFavorites,
  toggleFavorite,
} from "./timeframe-favorites.ts";
import { ScrollHint } from "../../components/ScrollHint.tsx";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { getPipDigits, spreadInPips, tickSizeDecimals } from "./utils.ts";
import { MenuButton, ToolbarDropdown } from "./toolbar-menu.tsx";
import { ModeSwitcher } from "./WorkspaceMode.tsx";
// Menus, the picker and the trading guard are opened from the toolbar; keeping
// them out of the entry chunk is 47.1, the toolbar itself stays eager.
const TradingLockControl = lazy(() =>
  import("../../ocd/TradingLockControl.tsx").then((module) => ({
    default: module.TradingLockControl,
  })),
);
const ChartTemplatesMenu = lazy(() =>
  import("./ChartTemplatesMenu.tsx").then((module) => ({ default: module.ChartTemplatesMenu })),
);
const ChartSnapshotMenu = lazy(() =>
  import("./ChartSnapshotMenu.tsx").then((module) => ({ default: module.ChartSnapshotMenu })),
);
const SymbolSearchDialog = lazy(() =>
  import("./SymbolSearchDialog.tsx").then((module) => ({ default: module.SymbolSearchDialog })),
);
const IndicatorMenu = lazy(() =>
  import("./IndicatorMenu.tsx").then((module) => ({ default: module.IndicatorMenu })),
);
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
  onRightPanel: (p: "order" | "dom" | "positions" | "watchlist" | "alerts" | "news" | "tv-analysis") => void;
  showRightPanel: boolean;
  onToggleRightPanel: () => void;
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
  modeSwitcher?: ReactNode;
  onOpenIndicatorSettings?: (uid: string) => void;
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
export function ChartToolbar({
  selectedSymbol,
  symbols,
  onSymbolChange,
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
  modeSwitcher,
}: ChartToolbarProps) {
  const [showSymbolSearch, setShowSymbolSearch] = useState(false);
  const [favorites, setFavorites] = useState<Timeframe[]>(loadFavorites);
  const [fullscreen, setFullscreen] = useState(
    () => typeof document !== "undefined" && Boolean(document.fullscreenElement),
  );
  const { showBidAsk, themeId } = useChartPreferences();
  const narrow = useNarrowToolbar();
  useEffect(
    () =>
      onKvChange((key) => {
        if (key === FAVORITES_KEY) setFavorites(loadFavorites());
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
  const selectTimeframe = (tf: Timeframe) => onTimeframeChange(tf);
  const spread = tick
    ? spreadInPips(tick.bid, tick.ask, getPipDigits(symbolInfo, selectedSymbol)).toFixed(1)
    : "--";
  const pickPanel = (
    panel: "order" | "dom" | "positions" | "watchlist" | "alerts" | "news" | "tv-analysis",
  ) => {
    onRightPanel(panel);
    if (!showRightPanel) onToggleRightPanel();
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
        <div className="mt-1 border-t border-border/60 pt-1">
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
      <div className="my-1 border-t border-border" />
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
      <div className="my-1 border-t border-border" />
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
  const alertsReplayPanel = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Alerts and replay
      </p>
      {REPLAY_ENABLED && replayAccountId != null && (
        <button
          type="button"
          aria-label="Replay"
          aria-pressed={replaySetupOpen || isReplaying}
          title="Replay Mode"
          onClick={() => {
            onToggleReplaySetup?.();
            close();
          }}
          className={cn(
            "flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs hover:bg-secondary",
            isReplaying ? "bg-primary/15 text-primary" : "text-muted-foreground",
          )}
        >
          <History className="h-3.5 w-3.5" />
          <span className="flex-1">Replay</span>
          <span className="text-[10px] text-muted-foreground/70">R</span>
        </button>
      )}
      <MenuButton
        icon={Bell}
        label="Alerts"
        shortcut="Alt+Shift+A"
        active={showRightPanel && rightPanel === "alerts"}
        onClick={() => {
          pickPanel("alerts");
          close();
        }}
      />
      <p className="px-3 pt-2 text-[10px] text-muted-foreground">
        Symbol alerts and market replay.
      </p>
    </>
  );
  const viewPanel = (close: () => void) => (
    <>
      <p className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Layout
      </p>
      {(
        [
          ["Order Panel", ArrowUpDown, "order"],
          ["Depth of Market", Layers, "dom"],
          ["Positions", ClipboardList, "positions"],
          ["Watchlist", Star, "watchlist"],
          ...(isHyperliquidMode() ? [] : [["News", Newspaper, "news"] as const]),
          ["TradingView Analysis", Gauge, "tv-analysis"],
        ] as Array<[string, LucideIcon, "order" | "dom" | "positions" | "watchlist" | "news" | "tv-analysis"]>
      ).map(([label, icon, panel]) => (
        <MenuButton
          key={label}
          icon={icon}
          label={label}
          shortcut="Alt+L"
          active={showRightPanel && rightPanel === panel}
          onClick={() => {
            pickPanel(panel);
            close();
          }}
        />
      ))}
      <MenuButton
        icon={showRightPanel ? PanelRightClose : PanelRightOpen}
        label={showRightPanel ? "Hide side panel" : "Show side panel"}
        shortcut="Alt+B"
        onClick={() => {
          onToggleRightPanel();
          close();
        }}
      />
      <div className="my-1 border-t border-border" />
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
      <div className="my-1 border-t border-border" />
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
  return (
    <ScrollHint
      wrapperClassName="shrink-0 border-b border-border/40 bg-card"
      className="flex items-center gap-1 px-2 py-1 text-xs flex-nowrap md:overflow-visible"
    >
      {modeSwitcher ?? <ModeSwitcher />}
      <div className="relative shrink-0">
        <button
          onClick={() => setShowSymbolSearch(true)}
          className="flex items-center gap-1.5 rounded-md px-2.5 py-1.5 text-sm font-bold tracking-tight hover:bg-secondary"
        >
          {selectedSymbol}
          <span aria-hidden="true" className="text-[10px] opacity-60">▾</span>
        </button>
        <Suspense fallback={null}>
          <SymbolSearchDialog
            open={showSymbolSearch}
            symbols={symbols}
            selectedSymbol={selectedSymbol}
            onSelect={onSymbolChange}
            onClose={() => setShowSymbolSearch(false)}
          />
        </Suspense>
      </div>
      {tick && showBidAsk && (
        <div className="flex shrink-0 items-center gap-1 border-l border-r border-border px-1.5 md:gap-1.5 md:px-2">
          <span className="inline-flex items-center gap-1 rounded bg-buy/15 px-1 py-0.5 font-mono text-[12px] font-bold tabular-nums tracking-tight text-buy md:px-1.5 md:text-[13px]">
            {formatNumber(tick.bid, symbolInfo?.tickSize ? tickSizeDecimals(symbolInfo.tickSize) || 2 : 5)}
          </span>
          <span className="text-xs font-medium text-muted-foreground">/</span>
          <span className="inline-flex items-center gap-1 rounded bg-sell/15 px-1 py-0.5 font-mono text-[12px] font-bold tabular-nums tracking-tight text-sell md:px-1.5 md:text-[13px]">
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
      {favorites.length > 0 && (
        <div className="flex min-w-0 items-center gap-0.5 overflow-x-auto no-scrollbar">
          {favorites.map((tf) => (
            <button
              key={tf}
              onClick={() => selectTimeframe(tf)}
              title={`Switch to ${tf}`}
              className={cn(
                "rounded-md px-2 py-1 text-xs font-medium transition-all",
                tf === timeframe
                  ? "bg-primary text-primary-foreground shadow-sm"
                  : "text-muted-foreground hover:bg-secondary/80 hover:text-foreground",
              )}
            >
              {tf}
            </button>
          ))}
        </div>
      )}
      <div className="mx-1 h-4 shrink-0 border-l border-border" />
      <ToolbarDropdown
        label="Indicators and templates"
        icon={LineChart}
        indicatorCount={activeIndicators.length}
        badge={
          activeIndicators.length > 0 ? (
            <span className="rounded-full bg-primary px-1 text-[9px] text-primary-foreground">
              {activeIndicators.length}
            </span>
          ) : null
        }
      >
        {() => indicatorPanel()}
      </ToolbarDropdown>
      <ToolbarDropdown label="Drawing and layers" icon={Pencil}>
        {(close) => drawingPanel(close)}
      </ToolbarDropdown>
      {!narrow && (
        <>
          <ToolbarDropdown label="Alerts and replay" icon={Bell}>
            {(close) => alertsReplayPanel(close)}
          </ToolbarDropdown>
          <ToolbarDropdown label="View" icon={SlidersHorizontal} align="right">
            {(close) => viewPanel(close)}
          </ToolbarDropdown>
        </>
      )}
      {narrow && (
        <ToolbarDropdown label="More actions" icon={MoreHorizontal} align="right">
          {(close) => (
            <>
              {alertsReplayPanel(close)}
              <div className="my-1 border-t border-border" />
              {viewPanel(close)}
            </>
          )}
        </ToolbarDropdown>
      )}
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <Suspense fallback={null}>
          <TradingLockControl baseUrl="" variant="topbar" />
        </Suspense>
      </div>
    </ScrollHint>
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
  const menu = useMemo(() => intervalMenu(customs), [customs]);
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
        onClick={() => setOpen((value) => !value)}
        title="Chart interval"
        className={cn(
          "flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium transition-colors",
          open ? "bg-secondary text-foreground" : "hover:bg-secondary/80 text-muted-foreground hover:text-foreground",
        )}
      >
        {timeframe}
        <span className={cn("text-[10px] transition-transform", open && "rotate-180")}>▾</span>
      </button>
      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div className="absolute left-0 top-full z-50 mt-1 max-h-[70vh] w-56 overflow-y-auto rounded-lg border border-border bg-card/95 py-1 shadow-2xl backdrop-blur-xl">
            <div className="px-3 py-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Interval
            </div>
            {menu.map((meta, index) => {
              const favorited = favorites.includes(meta.tf);
              const newUnit = index === 0 || menu[index - 1]!.unit !== meta.unit;
              return (
                <div key={meta.tf}>
                  {newUnit && (
                    <div className="mt-1 border-t border-border/60 px-3 pb-1 pt-1.5 text-[9px] font-semibold uppercase tracking-wider text-muted-foreground/70">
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
                          "h-3.5 w-3.5 transition-colors",
                          favorited ? "fill-primary text-primary" : "text-muted-foreground group-hover:text-primary",
                        )}
                      />
                    </button>
                  </div>
                </div>
              );
            })}
            <div className="mt-1 flex items-center gap-1 border-t border-border px-2 pb-1.5 pt-2">
              <input
                type="number"
                min={1}
                step={1}
                value={draftStep}
                onChange={(event) => setDraftStep(event.target.value)}
                aria-label="Custom interval size"
                className="w-16 rounded border border-border bg-secondary px-1 py-1 text-xs text-foreground"
              />
              <select
                value={draftUnit}
                onChange={(event) => setDraftUnit(event.target.value as IntervalUnit)}
                aria-label="Custom interval unit"
                className="flex-1 rounded border border-border bg-secondary px-1 py-1 text-xs text-foreground"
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
                className="rounded border border-border px-1.5 py-1 text-muted-foreground hover:bg-secondary hover:text-foreground disabled:opacity-40"
              >
                <Plus className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

import {
  Activity,
  AlignCenter,
  ArrowDownRight,
  ArrowRight,
  ArrowUpDown,
  ArrowUpRight,
  CalendarDays,
  ChevronDown,
  Circle,
  Clock,
  Crosshair,
  Equal,
  Gauge,
  History,
  Info,
  Layers,
  Layers3,
  LineChart,
  type LucideIcon,
  Magnet,
  PanelRightClose,
  PanelRightOpen,
  Minus,
  Plus,
  MoveUpRight,
  MoveVertical,
  Newspaper,
  Pencil,
  Repeat,
  Ruler,
  Search,
  SlidersHorizontal,
  Spline,
  Square,
  Star,
  Trash2,
  TrendingUp,
  Triangle,
  Type,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useChartPreferences } from "../../hooks/useChartPreferences.ts";
import type { IndicatorType } from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import { cn, formatNumber } from "../../lib/utils.ts";
import { addCustomInterval, loadCustomIntervals, saveCustomIntervals } from "./custom-intervals.ts";
import {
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
  loadFavorites,
  saveFavorites,
  toggleFavorite,
} from "./timeframe-favorites.ts";
import { ScrollHint } from "../../components/ScrollHint.tsx";
import { ChartTemplatesMenu } from "./ChartTemplatesMenu.tsx";
import { IndicatorMenu } from "./IndicatorMenu.tsx";
import { isHyperliquidMode } from "../../hyperliquid/ui/mode.ts";
import { ChartSnapshotMenu } from "./ChartSnapshotMenu.tsx";
import { getPipDigits } from "./utils.ts";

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
  showIndicatorMenu: boolean;
  onToggleIndicatorMenu: () => void;
  drawingTool: DrawingTool;
  onDrawingTool: (t: DrawingTool) => void;
  drawings: DrawingLine[];
  onClearDrawings: () => void;
  rightPanel: string;
  onRightPanel: (p: "order" | "dom" | "watchlist" | "news" | "tv-analysis") => void;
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
  /** Account whose sessions can be replayed — shows the replay glyph button. */
  replayAccountId?: string | null;
  /** Replay Mode transport is open under the chart. */
  replaySetupOpen?: boolean;
  onToggleReplaySetup?: () => void;
  activePlugins?: string[];
  onTogglePlugin?: (id: string) => void;
  /** Replace the full indicator list (template load). Enables the templates menu. */
  onSetIndicators?: (indicators: IndicatorInstance[]) => void;
  /** Replace the full plugin list (template load). Enables the templates menu. */
  onSetPlugins?: (ids: string[]) => void;
  magnetMode?: MagnetMode;
  onCycleMagnet?: () => void;
  stayInDrawingMode?: boolean;
  onToggleStayInDrawingMode?: () => void;
  /** Chart tool row, rendered in this bar after the intervals. */
  tools?: ReactNode;
  /** Open an indicator's settings in the floating panel over the chart. */
  onOpenIndicatorSettings?: (uid: string) => void;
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
  tools,
}: ChartToolbarProps) {
  const [showSymbolSearch, setShowSymbolSearch] = useState(false);
  const [symbolFilter, setSymbolFilter] = useState("");
  const [favorites, setFavorites] = useState<Timeframe[]>(loadFavorites);
  const { showBidAsk } = useChartPreferences();

  const applyFavorites = (next: Timeframe[]) => {
    setFavorites(next);
    saveFavorites(next);
  };

  // Choosing a row only switches the chart. Favourites are the star's job:
  // auto-adding here turned every click into a toolbar button.
  const selectTimeframe = (tf: Timeframe) => onTimeframeChange(tf);

  const needle = symbolFilter.toLowerCase();
  const filteredSymbols = symbols.filter(
    (s) =>
      s.name.toLowerCase().includes(needle) ||
      (s.displayName ?? "").toLowerCase().includes(needle) ||
      (s.category || "").toLowerCase().includes(needle),
  );

  // Spread in pips/points: (ask - bid) / pipSize. Previously this multiplied
  // by contractSize which produced a meaningless quote-currency-per-lot number
  // (e.g. 9 pips on GBPJPY rendered as "900").
  const spread = tick
    ? ((tick.ask - tick.bid) * 10 ** getPipDigits(symbolInfo, selectedSymbol)).toFixed(1)
    : "--";

  return (
    <ScrollHint
      wrapperClassName="shrink-0 border-b border-border/40 bg-card"
      className="flex items-center gap-1 px-2 py-1 text-xs flex-nowrap md:overflow-visible"
    >
      {/* Symbol Selector — TradingView style */}
      <div className="relative shrink-0">
        <button
          onClick={() => setShowSymbolSearch((v) => !v)}
          className="flex items-center gap-1.5 px-2.5 py-1.5 rounded-md hover:bg-secondary font-bold text-sm tracking-tight"
        >
          {selectedSymbol}
          <ChevronDown className="h-3 w-3 opacity-60" />
        </button>

        {showSymbolSearch && (
          <>
            {/* Mobile: full-screen modal (avoids parent overflow clipping) */}
            <div
              className="md:hidden fixed inset-0 z-[100] bg-black/60"
              onClick={() => setShowSymbolSearch(false)}
            >
              <div
                className="fixed inset-x-0 top-0 bg-card border-b border-border shadow-2xl flex flex-col max-h-[85vh]"
                onClick={(e) => e.stopPropagation()}
              >
                <div className="flex items-center gap-2 p-3 border-b border-border">
                  <Search className="h-4 w-4 text-muted-foreground shrink-0" />
                  <input
                    autoFocus
                    placeholder="Search symbols..."
                    value={symbolFilter}
                    onChange={(e) => setSymbolFilter(e.target.value)}
                    className="flex-1 bg-transparent text-base outline-none"
                  />
                  <button
                    onClick={() => {
                      setShowSymbolSearch(false);
                      setSymbolFilter("");
                    }}
                    className="p-1.5 rounded-md hover:bg-secondary"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </div>
                <div className="flex-1 overflow-y-auto overscroll-contain">
                  {filteredSymbols.length === 0 ? (
                    <div className="px-4 py-8 text-center text-sm text-muted-foreground">
                      No symbols match &ldquo;{symbolFilter}&rdquo;
                    </div>
                  ) : (
                    filteredSymbols.map((s) => (
                      <button
                        key={s.id || s.name}
                        onClick={() => {
                          onSymbolChange(s.name);
                          setShowSymbolSearch(false);
                          setSymbolFilter("");
                        }}
                        className={cn(
                          "w-full flex items-center justify-between px-4 py-3 text-base hover:bg-secondary border-b border-border/40 active:bg-secondary",
                          s.name === selectedSymbol && "bg-secondary",
                        )}
                      >
                        <div className="flex flex-col items-start">
                          <span className="font-semibold">{s.name}</span>
                          {s.displayName && s.displayName !== s.name && (
                            <span className="text-xs text-muted-foreground">{s.displayName}</span>
                          )}
                        </div>
                        <span className="text-muted-foreground text-xs uppercase tracking-wide">
                          {s.category || s.assetClass}
                        </span>
                      </button>
                    ))
                  )}
                </div>
              </div>
            </div>

            {/* Desktop: absolute dropdown */}
            <div className="hidden md:block absolute top-full left-0 z-50 mt-1 w-64 bg-card border border-border rounded-lg shadow-xl overflow-hidden">
              <input
                autoFocus
                placeholder="Search symbols..."
                value={symbolFilter}
                onChange={(e) => setSymbolFilter(e.target.value)}
                className="w-full px-3 py-2 text-sm border-b border-border bg-card"
              />
              <div className="max-h-60 overflow-y-auto">
                {filteredSymbols.map((s) => (
                  <button
                    key={s.id || s.name}
                    onClick={() => {
                      onSymbolChange(s.name);
                      setShowSymbolSearch(false);
                      setSymbolFilter("");
                    }}
                    className={cn(
                      "w-full flex items-center justify-between px-3 py-1.5 text-sm hover:bg-secondary",
                      s.name === selectedSymbol && "bg-secondary",
                    )}
                  >
                    <span className="font-medium">{s.name}</span>
                    {s.displayName && s.displayName !== s.name && (
                      <span className="text-xs text-muted-foreground ml-2 mr-auto">{s.displayName}</span>
                    )}
                    <span className="text-muted-foreground text-xs">{s.category}</span>
                  </button>
                ))}
              </div>
            </div>
          </>
        )}
      </div>

      {/* Live Price — bid / ask badges like TradingView */}
      {tick && showBidAsk && (
        <div className="flex items-center gap-1 md:gap-1.5 px-1.5 md:px-2 border-l border-r border-border shrink-0">
          <span className="inline-flex items-center gap-1 px-1 md:px-1.5 py-0.5 rounded bg-[#0ecb81]/15 text-[#0ecb81] font-mono font-bold text-[12px] md:text-[13px] tabular-nums tracking-tight">
            {formatNumber(
              tick.bid,
              symbolInfo?.tickSize ? String(symbolInfo.tickSize).split(".")[1]?.length || 2 : 5,
            )}
          </span>
          <span className="text-muted-foreground text-[10px] font-medium">/</span>
          <span className="inline-flex items-center gap-1 px-1 md:px-1.5 py-0.5 rounded bg-[#f6465d]/15 text-[#f6465d] font-mono font-bold text-[12px] md:text-[13px] tabular-nums tracking-tight">
            {formatNumber(
              tick.ask,
              symbolInfo?.tickSize ? String(symbolInfo.tickSize).split(".")[1]?.length || 2 : 5,
            )}
          </span>
          <span className="text-muted-foreground text-[10px] font-medium ml-0.5 hidden md:inline">
            Sprd: {spread}
          </span>
        </div>
      )}

      {/* Timeframe Selector — one dropdown, star to favourite */}
      <TimeframeDropdown
        timeframe={timeframe}
        favorites={favorites}
        onSelect={selectTimeframe}
        onToggleFavorite={(tf) =>
          applyFavorites(toggleFavorite(favorites, tf))
        }
      />
      {favorites.length > 0 && (
        // Many favourites must scroll inside their own strip instead of pushing
        // the chart tools off the bar.
        <div className="flex min-w-0 items-center gap-0.5 overflow-x-auto no-scrollbar">
          {favorites.map((tf) => (
            <button
              key={tf}
              onClick={() => selectTimeframe(tf)}
              title={`Switch to ${tf}`}
              className={cn(
                "px-2 py-1 rounded-md text-xs font-medium transition-all",
                tf === timeframe
                  ? "bg-primary text-primary-foreground shadow-sm"
                  : "hover:bg-secondary/80 text-muted-foreground hover:text-foreground",
              )}
            >
              {tf}
            </button>
          ))}
        </div>
      )}

      {tools && (
        <>
          <div className="mx-1 h-4 shrink-0 border-l border-border" />
          {/* Chart tools were a desktop-only row at the bottom; keep that rule.
              They need a wider breakpoint now that they share the top row. */}
          <div className="hidden shrink-0 items-center gap-0.5 min-[900px]:flex">{tools}</div>
        </>
      )}

      <div className="ml-auto flex shrink-0 items-center gap-1">
        {/* Session replay — one glyph; the transport lives under the chart.
            Accent marks "replay is running", neutral means idle. */}
        {REPLAY_ENABLED && replayAccountId != null && (
          <button
            type="button"
            onClick={onToggleReplaySetup}
            aria-label="Replay"
            aria-pressed={replaySetupOpen || isReplaying}
            title="Replay Mode"
            className={cn(
              "shrink-0 rounded-md p-1.5 transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary",
              isReplaying
                ? "bg-primary/15 text-primary"
                : "text-muted-foreground hover:bg-secondary hover:text-foreground",
            )}
          >
            <History className="h-4 w-4" />
          </button>
        )}

        <ChartSnapshotMenu symbol={selectedSymbol} timeframe={timeframe} />
      </div>

    </ScrollHint>
  );
}

/**
 * One dropdown for every interval. The trailing star toggles a favourite
 * without changing the interval; the interval row reads that set (roadmap 1.3).
 */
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
        <ChevronDown className={cn("h-3 w-3 transition-transform", open && "rotate-180")} />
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
                        meta.tf === timeframe
                          ? "font-medium text-foreground"
                          : "text-muted-foreground",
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
                          favorited
                            ? "fill-primary text-primary"
                            : "text-muted-foreground group-hover:text-primary",
                        )}
                      />
                    </button>
                  </div>
                </div>
              );
            })}

            {/* Custom interval: number with steppers, unit, plus. */}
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
                {(["tick", "sec", "min", "hour", "day", "week", "month", "year"] as const).map(
                  (unit) => (
                    <option key={unit} value={unit}>
                      {unit === "tick" ? "ticks" : `${unit}s`}
                    </option>
                  ),
                )}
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

/**
 * The second row of the old toolbar, moved under the chart next to the bottom
 * panel tabs. Menus open upward, so the row works from the bottom edge.
 */
export function ChartToolbarTools({
  activeIndicators,
  onToggleIndicator,
  onRemoveIndicator,
  onUpdateIndicatorPane,
  showIndicatorMenu,
  onOpenIndicatorSettings,
  onToggleIndicatorMenu,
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
}: ChartToolbarProps) {
  // Choosing a panel must also show it: with the side panel hidden these
  // buttons used to set the selection and change nothing on screen.
  const pickPanel = (panel: "order" | "dom" | "watchlist" | "news" | "tv-analysis") => {
    onRightPanel(panel);
    if (!showRightPanel) onToggleRightPanel();
  };

  return (
    <div className="flex items-center gap-0.5">
      {/* Chart layout templates (save/load/autosave) */}
      {onSetIndicators && onSetPlugins && (
        <ChartTemplatesMenu
          activeIndicators={activeIndicators}
          onSetIndicators={onSetIndicators}
          activePlugins={activePlugins}
          onSetPlugins={onSetPlugins}
          placement="down"
        />
      )}

      <div className="h-4 border-l border-border mx-1" />

      {/* Indicators */}
      <div className="relative">
        <button
          onClick={onToggleIndicatorMenu}
          title="Indicators"
          aria-label="Indicators"
          className={cn(
            "flex items-center gap-1 px-2 py-1 rounded text-xs",
            activeIndicators.length > 0
              ? "bg-primary/20 text-primary"
              : "hover:bg-secondary text-muted-foreground",
          )}
        >
          <LineChart className="h-4 w-4" />
          {activeIndicators.length > 0 && (
            <span className="bg-primary text-primary-foreground rounded-full px-1 text-[9px]">
              {activeIndicators.length}
            </span>
          )}
        </button>

        {showIndicatorMenu && (
          <IndicatorMenu
            instances={activeIndicators}
            onToggle={onToggleIndicator}
            onRemove={onRemoveIndicator}
            onUpdatePane={onUpdateIndicatorPane}
            onOpenSettings={(uid) => {
              // The panel opens over the chart; the dropdown must not sit on it.
              onOpenIndicatorSettings?.(uid);
              onToggleIndicatorMenu?.();
            }}
            placement="down"
          />
        )}
      </div>

      {/* Drawing Tools — pencil icon with dropdown */}
      <DrawingToolsDropdown
        drawingTool={drawingTool}
        onDrawingTool={onDrawingTool}
        drawings={drawings}
        onClearDrawings={onClearDrawings}
        magnetMode={magnetMode}
        onCycleMagnet={onCycleMagnet}
        stayInDrawingMode={stayInDrawingMode}
        onToggleStayInDrawingMode={onToggleStayInDrawingMode}
        placement="down"
      />
      {onTogglePlugin && (
        <PluginsDropdown
          activePlugins={activePlugins}
          onTogglePlugin={onTogglePlugin}
          placement="down"
        />
      )}

      <div className="h-4 border-l border-border mx-1" />

      {/* Right Panel Toggles */}
      <ToolButton
        icon={ArrowUpDown}
        tooltip="Order Panel"
        active={showRightPanel && rightPanel === "order"}
        onClick={() => pickPanel("order")}
      />
      <ToolButton
        icon={Layers}
        tooltip="Depth of Market"
        active={showRightPanel && rightPanel === "dom"}
        onClick={() => pickPanel("dom")}
      />
      <ToolButton
        icon={Star}
        tooltip="Watchlist"
        active={showRightPanel && rightPanel === "watchlist"}
        onClick={() => pickPanel("watchlist")}
      />
      {/* The news panel is sample data; a live broker must not show it. */}
      {!isHyperliquidMode() && (
        <ToolButton
          icon={Newspaper}
          tooltip="News"
          active={showRightPanel && rightPanel === "news"}
          onClick={() => pickPanel("news")}
        />
      )}
      <ToolButton
        icon={Gauge}
        tooltip="TradingView Analysis"
        active={showRightPanel && rightPanel === "tv-analysis"}
        onClick={() => pickPanel("tv-analysis")}
      />
      <div className="h-4 border-l border-border mx-1" />
      <ToolButton
        icon={showRightPanel ? PanelRightClose : PanelRightOpen}
        tooltip={showRightPanel ? "Hide side panel" : "Show side panel"}
        active={false}
        onClick={onToggleRightPanel}
      />
    </div>
  );
}

export function ToolButton({
  icon: Icon,
  tooltip,
  active,
  onClick,
}: {
  icon: LucideIcon;
  tooltip: string;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      onClick={onClick}
      title={tooltip}
      className={cn(
        "px-1.5 py-1 rounded",
        active ? "bg-primary/20 text-primary" : "hover:bg-secondary text-muted-foreground",
      )}
    >
      <Icon className="h-3.5 w-3.5" />
    </button>
  );
}

const CHART_PLUGIN_ITEMS = [
  { id: "crosshair", icon: Crosshair, label: "Crosshair Highlight" },
  { id: "session", icon: Clock, label: "Session Highlighting" },
  { id: "session-breaks", icon: CalendarDays, label: "Session Breaks" },
  { id: "bands", icon: AlignCenter, label: "Bands Indicator" },
  { id: "tooltip", icon: Info, label: "OHLCV Tooltip" },
  { id: "delta-tooltip", icon: Activity, label: "Delta Tooltip" },
] satisfies Array<{ id: string; icon: LucideIcon; label: string }>;

function PluginsDropdown({
  activePlugins,
  onTogglePlugin,
  placement = "down",
}: {
  activePlugins: string[];
  onTogglePlugin: (id: string) => void;
  placement?: "down" | "up";
}) {
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  const isActive = activePlugins.length > 0;

  return (
    <div ref={containerRef} className="relative">
      <button
        onClick={() => setOpen((v) => !v)}
        title="Chart Plugins"
        className={cn(
          "flex items-center gap-1 px-1.5 py-1 rounded",
          isActive ? "bg-primary/20 text-primary" : "hover:bg-secondary text-muted-foreground",
        )}
      >
        <SlidersHorizontal className="h-3.5 w-3.5" />
        {isActive && (
          <span className="bg-primary text-primary-foreground rounded-full px-1 text-[9px]">
            {activePlugins.length}
          </span>
        )}
      </button>

      {open && (
        <div
          className={cn(
            "absolute left-0 z-50 overflow-y-auto bg-card border border-border rounded-lg shadow-xl py-1 min-w-[190px]",
            placement === "up" ? "bottom-full mb-1 max-h-[60vh]" : "top-full mt-1",
          )}
        >
          {CHART_PLUGIN_ITEMS.map(({ id, icon: Icon, label }) => {
            const isOn = activePlugins.includes(id);
            return (
              <button
                key={id}
                onClick={() => onTogglePlugin(id)}
                className={cn(
                  "w-full flex items-center gap-2.5 px-3 py-1.5 text-sm hover:bg-secondary text-left",
                  isOn && "bg-secondary text-primary",
                )}
              >
                <Icon className="h-3.5 w-3.5 shrink-0" />
                <span className="flex-1">{label}</span>
                {isOn && <span className="text-[10px] text-primary font-medium">ON</span>}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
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

function DrawingOptionToggle({
  icon: Icon,
  label,
  enabled,
  onToggle,
}: {
  icon: LucideIcon;
  label: string;
  enabled: boolean;
  onToggle?: () => void;
}) {
  if (!onToggle) return null;
  return (
    <button
      type="button"
      onClick={onToggle}
      className={cn(
        "w-full flex items-center gap-2.5 px-3 py-1.5 text-sm hover:bg-secondary text-left",
        enabled && "text-primary",
      )}
    >
      <Icon className="h-3.5 w-3.5 shrink-0" />
      <span className="flex-1">{label}</span>
      {enabled && <span className="text-[10px] text-primary font-medium">ON</span>}
    </button>
  );
}

function DrawingToolsDropdown({
  drawingTool,
  onDrawingTool,
  drawings,
  onClearDrawings,
  magnetMode,
  onCycleMagnet,
  stayInDrawingMode,
  onToggleStayInDrawingMode,
  placement = "down",
}: {
  drawingTool: DrawingTool;
  onDrawingTool: (t: DrawingTool) => void;
  drawings: DrawingLine[];
  onClearDrawings: () => void;
  magnetMode: MagnetMode;
  onCycleMagnet?: () => void;
  stayInDrawingMode: boolean;
  onToggleStayInDrawingMode?: () => void;
  placement?: "down" | "up";
}) {
  const [open, setOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  const isActive = drawingTool !== "none";

  const handleSelect = (t: DrawingTool) => {
    onDrawingTool(drawingTool === t ? "none" : t);
    setOpen(false);
  };

  const handleClear = () => {
    onClearDrawings();
    setOpen(false);
  };

  return (
    <div ref={containerRef} className="relative">
      <button
        onClick={() => setOpen((v) => !v)}
        title="Drawing Tools"
        className={cn(
          "px-1.5 py-1 rounded",
          isActive ? "bg-primary/20 text-primary" : "hover:bg-secondary text-muted-foreground",
        )}
      >
        <Pencil className="h-3.5 w-3.5" />
      </button>

      {open && (
        <div
          className={cn(
            "absolute left-0 z-50 overflow-y-auto bg-card border border-border rounded-lg shadow-xl py-1 min-w-[190px]",
            placement === "up" ? "bottom-full mb-1 max-h-[60vh]" : "top-full mt-1",
          )}
        >
          {DRAWING_TOOLS.map(({ tool, icon: Icon, label, shortcut }) => (
            <button
              key={tool}
              onClick={() => handleSelect(tool)}
              className={cn(
                "w-full flex items-center gap-2.5 px-3 py-1.5 text-sm hover:bg-secondary text-left",
                drawingTool === tool && "bg-secondary text-primary",
              )}
            >
              <Icon className="h-3.5 w-3.5 shrink-0" />
              <span className="flex-1">{label}</span>
              <span className="text-[10px] text-muted-foreground/60">{shortcut}</span>
            </button>
          ))}

          <div className="my-1 border-t border-border" />
          <DrawingOptionToggle
            icon={Magnet}
            label={
              magnetMode === "strong"
                ? "Magnet: strong"
                : magnetMode === "weak"
                  ? "Magnet: weak"
                  : "Magnet: off"
            }
            enabled={magnetMode !== "none"}
            onToggle={onCycleMagnet}
          />
          <DrawingOptionToggle
            icon={Repeat}
            label="Stay in drawing mode"
            enabled={stayInDrawingMode}
            onToggle={onToggleStayInDrawingMode}
          />

          {drawings.length > 0 && (
            <>
              <div className="my-1 border-t border-border" />
              <button
                onClick={handleClear}
                className="w-full flex items-center gap-2.5 px-3 py-1.5 text-sm hover:bg-secondary text-muted-foreground text-left"
              >
                <Trash2 className="h-3.5 w-3.5 shrink-0" />
                Clear All
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

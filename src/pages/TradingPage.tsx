import { useCallback, useEffect, useRef, useState } from "react";
import { MobileAccountBar, MobileTradingPanel } from "../components/MobileTradingPanel.tsx";
import { NewsFeed as MarketNewsFeed } from "../components/TradingPowerFeatures.tsx";
import { TradingViewTechnicalAnalysis } from "../components/TradingViewWidgets.tsx";
import { safeStorage } from "../lib/safe-storage.ts";
import type { PlaceOrderInput } from "../services/schemas.ts";
import { updateChartPreferences } from "../hooks/useChartPreferences.ts";
import { useAlertLog } from "../ocd/alerts.ts";
import { useTradingStore } from "../services/store.tsx";
import { useTerminal } from "../terminal/use-terminal.ts";
import { BottomPanel } from "./trading/BottomPanel.tsx";
import { ChartPanel, OPEN_CHART_SETTINGS } from "./trading/ChartPanel.tsx";
import { ChartToolbar, ChartToolbarTools, type ChartToolbarProps } from "./trading/ChartToolbar.tsx";
import { chartThemeFor, REPLAY_ENABLED } from "./trading/constants.ts";
import { DOMPanel } from "./trading/DOMPanel.tsx";
import { MarketClosedBanner } from "./trading/MarketClosedBanner.tsx";
import { OrderPanel } from "./trading/OrderPanel.tsx";
import { AlertsPanel } from "./trading/AlertsPanel.tsx";
import { collectAlerts, withoutAlert } from "./trading/alerts-view.ts";
import { AlertDialog } from "./trading/IndicatorLegends.tsx";
import { toggleReplayArming } from "./trading/replay-actions.ts";
import { ReplayTransport } from "./trading/ReplayTransport.tsx";
import { WatchlistPanel } from "./trading/WatchlistPanel.tsx";
import { PositionsPanel } from "./trading/PositionsPanel.tsx";
import { hexToHslTriplet } from "./trading/utils.ts";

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
    removeDrawing,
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

  // The chart owns the surface color. A background picked in Chart Settings
  // (or restored from a template) must repaint the panels too, otherwise the
  // terminal shows two plates. Mirror it onto the theme properties panels use.
  const chartBackground =
    chartPrefs.colorBackground ||
    chartThemeFor(chartPrefs.themeId, isDark).colors.background;
  useEffect(() => {
    const root = document.querySelector<HTMLElement>(".opencharts");
    const hsl = hexToHslTriplet(chartBackground);
    if (!root || !hsl) return;
    root.style.setProperty("--background", hsl);
    root.style.setProperty("--card", hsl);
  }, [chartBackground]);

  // ── Layout state ──
  const [showIndicatorMenu, setShowIndicatorMenu] = useState(false);
  /** Indicator whose settings sit in the floating panel over the chart. */
  const [indicatorSettingsUid, setIndicatorSettingsUid] = useState<string | null>(null);
  const [bottomTab, setBottomTab] = useState<
    "positions" | "orders" | "history" | "journal" | "calendar" | "news"
  >("positions");
  // A chart bubble's popover link opens the Calendar tab under the chart.
  useEffect(() => {
    const open = () => setBottomTab("calendar");
    window.addEventListener("oc-calendar-open", open);
    return () => window.removeEventListener("oc-calendar-open", open);
  }, []);
  const [rightPanel, setRightPanel] = useState<
    "order" | "dom" | "positions" | "watchlist" | "alerts" | "news" | "tv-analysis"
  >("order");
  /** Alert the side panel is editing; the dialog is shared with the legend. */
  const [editingAlert, setEditingAlert] = useState<{ uid: string; id: string } | null>(null);
  const [showRightPanel, setShowRightPanel] = useState(true);
  const [mobilePanelOpen, setMobilePanelOpen] = useState(false);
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
  const resizingRef = useRef(false);
  const resizeStartY = useRef(0);
  const resizeStartH = useRef(0);

  const handleResizeStart = useCallback(
    (e: React.MouseEvent | React.TouchEvent) => {
      e.preventDefault();
      resizingRef.current = true;
      const clientY = "touches" in e ? e.touches[0]!.clientY : e.clientY;
      resizeStartY.current = clientY;
      resizeStartH.current = bottomPanelHeight;

      const onMove = (ev: MouseEvent | TouchEvent) => {
        if (!resizingRef.current) return;
        const y = "touches" in ev ? ev.touches[0]!.clientY : (ev as MouseEvent).clientY;
        const delta = resizeStartY.current - y;
        const newH = Math.max(
          MIN_BOTTOM_PANEL_HEIGHT,
          Math.min(600, resizeStartH.current + delta),
        );
        setBottomPanelHeight(newH);
      };
      const onUp = () => {
        resizingRef.current = false;
        setBottomPanelHeight((h) => {
          safeStorage.setItem("bottomPanelHeight", String(h));
          return h;
        });
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        window.removeEventListener("touchmove", onMove);
        window.removeEventListener("touchend", onUp);
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
      window.addEventListener("touchmove", onMove, { passive: false });
      window.addEventListener("touchend", onUp);
    },
    [bottomPanelHeight],
  );

  const ticks = useTradingStore((s) => s.ticks);

  // One prop bag feeds both toolbar rows so the two never drift apart.
  const toolbarProps: ChartToolbarProps = {
    selectedSymbol,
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
    onRightPanel: setRightPanel,
    showRightPanel,
    onToggleRightPanel: () => setShowRightPanel((v) => !v),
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
  };

  return (

    <div className="flex flex-col h-full overflow-hidden bg-background">
      {/* ── Mobile Account Bar (small screens only) ────── */}
      <div className="md:hidden">
        <MobileAccountBar
          balance={account?.balance ?? 0}
          equity={account?.equity ?? account?.balance ?? 0}
          margin={account?.margin ?? 0}
          pnl={positionPnl}
        />
      </div>

      {/* ── Top Toolbar ──────────────────────────────────── */}
      <ChartToolbar
        {...toolbarProps}
        tools={<ChartToolbarTools {...toolbarProps} />}
      />

      <MarketClosedBanner symbolInfo={symbolInfo} />

      {/* ── Main Layout ──────────────────────────────────── */}
      <div className="flex flex-col md:flex-row flex-1 overflow-hidden">
        {/* Chart + Bottom Panel */}
        <div className="flex flex-col flex-1 min-w-0">
          {/* Chart Area */}
          <div className="flex-1 min-h-[200px] relative">
            <ChartPanel
              candles={replayCandles ?? candles ?? []}
              selectedSymbol={selectedSymbol}
              timeframe={timeframe}
              isDark={isDark}
              activeIndicators={activeIndicators}
              drawingTool={drawingTool}
              drawings={drawings}
              onAddDrawing={addDrawing}
              onUpdateDrawing={updateDrawing}
              onRemoveDrawing={removeDrawing}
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
              <ReplayTransport accountId={activeAccountId} />
            )}

          {/* ── Resize Handle ── */}
          <div
            onMouseDown={handleResizeStart}
            onTouchStart={handleResizeStart}
            className="hidden md:flex h-1.5 -my-[3px] z-10 cursor-row-resize items-center justify-center group touch-none"
          >
            <div className="w-10 h-[2px] rounded-full bg-transparent group-hover:bg-primary/60 transition-colors" />
          </div>

          {/* Bottom Panel (Positions / Orders / Journal / Calendar / News) */}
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
        </div>

        {/* Right Panel */}
        {showRightPanel && (
          <div className="hidden md:flex w-full md:w-[280px] xl:w-[320px] border-t md:border-t-0 md:border-l border-border/40 flex-col bg-card overflow-hidden shrink-0 md:max-h-none">
            {rightPanel === "order" && (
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
            )}
            {rightPanel === "dom" && <DOMPanel symbol={selectedSymbol} tick={tick} />}
            {rightPanel === "positions" && (
              <PositionsPanel
                prices={Object.fromEntries(
                  Object.entries(ticks).map(([id, row]) => [id, (row.bid + row.ask) / 2]),
                )}
                specs={Object.fromEntries(
                  symbols.map((row) => [row.id, { tickSize: row.tickSize, tickValue: row.tickValue }]),
                )}
                symbol={selectedSymbol}
                onSelectSymbol={setSelectedSymbol}
              />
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
                onOpenSettings={() =>
                  window.dispatchEvent(new Event(OPEN_CHART_SETTINGS))
                }
              />
            )}
            {rightPanel === "news" && (
              <div className="flex-1 overflow-y-auto p-2 space-y-2">
                <MarketNewsFeed symbol={selectedSymbol} />
              </div>
            )}
            {rightPanel === "tv-analysis" && (
              <div className="flex-1 overflow-hidden">
                <TradingViewTechnicalAnalysis
                  symbol={selectedSymbol}
                  theme={isDark ? "dark" : "light"}
                  interval={timeframe}
                  width="100%"
                  height="100%"
                />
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
            className="fixed bottom-20 right-4 z-40 bg-primary text-primary-foreground rounded-full w-14 h-14 flex items-center justify-center shadow-lg active:scale-95 transition-transform"
          >
            <span className="text-2xl font-bold">$</span>
          </button>
        )}
        {mobilePanelOpen && (
          <div className="fixed inset-x-0 bottom-0 z-50 max-h-[70vh] overflow-y-auto bg-card border-t border-border rounded-t-2xl shadow-2xl safe-area-bottom">
            <div className="flex justify-center py-1">
              <button
                onClick={() => setMobilePanelOpen(false)}
                className="w-10 h-1.5 rounded-full bg-muted-foreground/30"
              />
            </div>
            <MobileTradingPanel
              symbol={selectedSymbol}
              bid={tick?.bid}
              ask={tick?.ask}
              alerts={alertLog}
              positions={positions || []}
              onPlaceOrder={(order) => {
                if (oneClick) {
                  void submitOrderDirect({
                    ...order,
                    accountId: activeAccountId!,
                  } as PlaceOrderInput)
                    .then(onOrderSuccess)
                    .catch(() => {
                      // Already reported by submitOrderDirect.
                    });
                  setMobilePanelOpen(false);
                  return;
                }
                setConfirmOrder({
                  ...(order as PlaceOrderInput),
                  accountId: activeAccountId!,
                  _submit: () =>
                    submitOrderDirect({
                      ...order,
                      accountId: activeAccountId!,
                    } as PlaceOrderInput),
                });
                setMobilePanelOpen(false);
              }}
            />
          </div>
        )}
      </div>

      {/* Editing an alert from the panel reuses the legend's dialog. */}
      {(() => {
        if (!editingAlert) return null;
        const instance = activeIndicators.find((i) => i.uid === editingAlert.uid);
        const alert = instance?.alerts?.find((a) => a.id === editingAlert.id);
        if (!instance || !alert) return null;
        return (
          <AlertDialog
            instance={instance}
            alert={alert}
            timeframe={timeframe}
            onUpdate={(patch) => updateIndicator(instance.uid, patch)}
            onClose={() => setEditingAlert(null)}
          />
        );
      })()}
    </div>
  );
}


import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { IChartApi, IRange, ISeriesApi, Time } from "lightweight-charts";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import { safeStorage } from "../../lib/safe-storage.ts";
import { useCandles } from "../../services/queries.ts";
import { useTradingStore } from "../../services/store.tsx";
import { broadcastCrosshair, broadcastRange, type SyncChart } from "./chart-sync.ts";
import { ChartPanel, type ChartPanelProps } from "./ChartPanel.tsx";
import {
  fr,
  LAYOUTS_KEY,
  makeLayout,
  parseLayouts,
  serializeLayouts,
  setCell as patchCell,
  syncTargets,
  type ChartLayout,
  type LayoutCell,
  type LayoutSync,
  type StoredLayouts,
  type SyncKey,
} from "./chart-layouts.ts";
import { TIMEFRAMES, type Timeframe } from "./constants.ts";
import { getPipDigits } from "./utils.ts";

/**
 * The chart host (ROADMAP 61.7): 1 to 16 charts in a grid, each with its own
 * symbol and interval, plus per-layout sync of symbol, interval, crosshair and
 * visible range. The layout is data, saved by name and restored after reload.
 *
 * The primary cell (index 0) is the terminal's selected symbol, so the
 * watchlist and the toolbar keep working; the other cells hold their own view.
 */

const DEFAULT_LAYOUT = "default";

function loadLayouts(base: ChartPanelProps): StoredLayouts {
  const parsed = parseLayouts(safeStorage.getItem(LAYOUTS_KEY));
  if (parsed) return parsed;
  return {
    active: DEFAULT_LAYOUT,
    layouts: [makeLayout(DEFAULT_LAYOUT, 1, base.selectedSymbol, base.timeframe)],
  };
}

function CellView({
  cell,
  index,
  primary,
  multi,
  sync,
  replaying,
  base,
  onSelect,
  onChartReady,
  onUserInput,
}: {
  cell: LayoutCell;
  index: number;
  primary: boolean;
  multi: boolean;
  sync: LayoutSync;
  replaying: boolean;
  base: ChartPanelProps;
  onSelect: (index: number, patch: Partial<Pick<LayoutCell, "symbol" | "timeframe">>) => void;
  onChartReady: (cellId: string, chart: IChartApi, series: ISeriesApi<"Candlestick">) => void;
  onUserInput: (cellId: string) => void;
}) {
  const symbols = useTradingStore((state) => state.symbols);
  const tick = useTradingStore((state) => state.ticks[cell.symbol]);
  // The socket streams a bar for every symbol/timeframe the bridge receives,
  // so a secondary cell updates as live as the primary does (61.7).
  const liveBar = useTradingStore(
    (state) => state.liveCandleUpdates[`${cell.symbol}:${cell.timeframe}`],
  );
  // The primary cell reuses the terminal's own candles (they carry replay and
  // the live tick), and must not fetch them a second time: its query key
  // differs by limit, so React Query would not dedupe it.
  const own = useCandles(cell.symbol, cell.timeframe, undefined, undefined, !primary);
  const candles = primary ? base.candles : (own.data ?? []);
  const symbolInfo = primary ? base.symbolInfo : symbols.find((row) => row.name === cell.symbol);
  // The same helper the primary uses: a tick size alone would give BTCUSD one
  // decimal here and two there.
  const pipDigits = primary ? base.pipDigits : getPipDigits(symbolInfo, cell.symbol);
  const ready = useCallback(
    (chart: IChartApi, series: ISeriesApi<"Candlestick">) =>
      onChartReady(cell.id, chart, series),
    [cell.id, onChartReady],
  );
  return (
    // `h-full` matters: the chart is `h-full` of its parent, and a wrapper
    // without a height collapses it to a couple of pixels.
    <div
      className="relative h-full min-h-0 min-w-0 overflow-hidden"
      // A pan/zoom by the pointer is the only thing that may move the other
      // cells; a cell that fits its own data on load must not drag them.
      onPointerDown={() => onUserInput(cell.id)}
      onWheel={() => onUserInput(cell.id)}
    >
      {multi && !primary && (
        <div className="absolute right-1 top-1 z-10 flex items-center gap-1 rounded bg-card/85 px-1 py-0.5 text-[10px] backdrop-blur-sm">
          {/* A control whose change the sync switch immediately overrides is a
              lie, so it goes away while that switch is on. */}
          {!sync.symbol && (
          <select
            aria-label={`Chart ${index + 1} symbol`}
            value={cell.symbol}
            onChange={(event) => onSelect(index, { symbol: event.target.value })}
            className="max-w-[90px] bg-transparent text-foreground outline-none"
          >
            {symbols.map((symbol) => (
              <option key={symbol.name} value={symbol.name}>
                {symbol.name}
              </option>
            ))}
            {!symbols.some((symbol) => symbol.name === cell.symbol) && (
              <option value={cell.symbol}>{cell.symbol}</option>
            )}
          </select>
          )}
          {!sync.interval && (
          <select
            aria-label={`Chart ${index + 1} interval`}
            value={cell.timeframe}
            onChange={(event) =>
              onSelect(index, { timeframe: event.target.value as Timeframe })
            }
            className="bg-transparent text-foreground outline-none"
          >
            {TIMEFRAMES.map((timeframe) => (
              <option key={timeframe} value={timeframe}>
                {timeframe}
              </option>
            ))}
          </select>
          )}
        </div>
      )}
      <ChartPanel
        {...base}
        candles={candles}
        selectedSymbol={cell.symbol}
        timeframe={cell.timeframe}
        symbolInfo={symbolInfo}
        pipDigits={pipDigits}
        tick={primary ? base.tick : tick}
        onChartReady={ready}
        registerSnapshot={primary}
        // Drawings belong to the terminal's symbol. A secondary cell shows
        // none and its edits are dropped rather than saved under the wrong
        // symbol; per-cell drawings are a later step.
        drawings={primary ? base.drawings : []}
        drawingTool={primary ? base.drawingTool : "none"}
        onAddDrawing={primary ? base.onAddDrawing : () => {}}
        onUpdateDrawing={primary ? base.onUpdateDrawing : undefined}
        onUpdateDrawings={primary ? base.onUpdateDrawings : undefined}
        onRemoveDrawing={primary ? base.onRemoveDrawing : undefined}
        onRemoveDrawings={primary ? base.onRemoveDrawings : undefined}
        onDrawingToolSelect={primary ? base.onDrawingToolSelect : undefined}
        positions={primary ? base.positions : []}
        orders={primary ? base.orders : []}
        replayTradeEvents={primary ? base.replayTradeEvents : undefined}
        // With the replay switch on, the other cells stop painting the present
        // while the terminal replays: they hold their last fetched bar.
        liveCandle={
          primary ? base.liveCandle : sync.replay && replaying ? undefined : liveBar
        }
        drawingsEditable={primary}
        // A quick order is built from the *terminal's* selected symbol, so a
        // secondary cell offering it would place the primary's symbol at this
        // cell's price. Drawings, alerts and replay are the primary's too.
        onQuickOrder={primary ? base.onQuickOrder : undefined}
        onUndoDrawing={primary ? base.onUndoDrawing : undefined}
        onRedoDrawing={primary ? base.onRedoDrawing : undefined}
        onClearDrawings={primary ? base.onClearDrawings : undefined}
        onClearIndicators={primary ? base.onClearIndicators : undefined}
      />
    </div>
  );
}

/**
 * The layout as drawn: the primary cell always shows the terminal's symbol and
 * interval, and the sync switches mirror them into the other cells. Derived
 * during render instead of written back, so a symbol change costs no state
 * churn and the stored layout keeps what the user chose per cell.
 */
function viewOf(layout: ChartLayout, symbol: string, timeframe: Timeframe): ChartLayout {
  if (!layout.sync.symbol && !layout.sync.interval) {
    const first = layout.cells[0]!;
    if (first.symbol === symbol && first.timeframe === timeframe) return layout;
  }
  return {
    ...layout,
    cells: layout.cells.map((cell, index) =>
      index === 0
        ? { ...cell, symbol, timeframe }
        : {
            ...cell,
            symbol: layout.sync.symbol ? symbol : cell.symbol,
            timeframe: layout.sync.interval ? timeframe : cell.timeframe,
          },
    ),
  };
}

export function ChartGrid(props: ChartPanelProps) {
  const [store, setStore] = useState<StoredLayouts>(() => loadLayouts(props));
  const stored = store.layouts.find((entry) => entry.name === store.active) ?? store.layouts[0]!;
  const { selectedSymbol, timeframe } = props;
  const layout = useMemo(
    () => viewOf(stored, selectedSymbol, timeframe),
    [stored, selectedSymbol, timeframe],
  );
  const layoutRef = useRef(layout);
  useEffect(() => {
    layoutRef.current = layout;
  }, [layout]);

  // A layout is data: every change is persisted, so a reload restores it.
  useEffect(() => {
    safeStorage.setItem(LAYOUTS_KEY, serializeLayouts(store));
  }, [store]);

  const replaceLayout = useCallback((next: ChartLayout) => {
    setStore((prev) => ({
      active: next.name,
      layouts: prev.layouts.some((entry) => entry.name === next.name)
        ? prev.layouts.map((entry) => (entry.name === next.name ? next : entry))
        : [...prev.layouts, next],
    }));
  }, []);

  const onSelect = useCallback(
    (index: number, patch: Partial<Pick<LayoutCell, "symbol" | "timeframe">>) => {
      setStore((prev) => {
        const current = prev.layouts.find((entry) => entry.name === prev.active);
        if (!current) return prev;
        let next = patchCell(current, index, patch);
        const keys: SyncKey[] = [];
        if (patch.symbol !== undefined) keys.push("symbol");
        if (patch.timeframe !== undefined) keys.push("interval");
        for (const key of keys) {
          for (const target of syncTargets(current, key, index)) {
            // Index 0 mirrors the terminal's symbol/interval on every render,
            // so writing it here would only persist a value the view ignores.
            if (target === 0) continue;
            next = patchCell(next, target, patch);
          }
        }
        return {
          active: next.name,
          layouts: prev.layouts.map((entry) => (entry.name === next.name ? next : entry)),
        };
      });
    },
    [],
  );

  // ── Crosshair and visible-range sync ───────────────────────────────
  const charts = useRef(new Map<string, SyncChart>());
  const syncing = useRef(false);
  /** The last range a user pan produced; new cells catch up to it. */
  const lastRange = useRef<IRange<Time> | null>(null);
  /** Cells the pointer has moved since their chart was created. */
  const interacted = useRef(new Set<string>());
  /** Cells that still owe a catch-up once their first bars arrive. */
  const catchUp = useRef(new Set<string>());
  const onUserInput = useCallback((id: string) => {
    interacted.current.add(id);
  }, []);
  const onChartReady = useCallback(
    (id: string, chart: IChartApi, series: ISeriesApi<"Candlestick">) => {
      if (charts.current.get(id)?.chart === chart) return;
      charts.current.set(id, { chart, series });
      // A fresh instance fits its own data on load, which fires a range change:
      // it must not drag the other cells there, so it starts un-flagged and
      // instead catches up to the grid's last user range.
      interacted.current.delete(id);
      catchUp.current.add(id);
      chart.subscribeCrosshairMove((param) => {
        if (!layoutRef.current.sync.crosshair || syncing.current) return;
        syncing.current = true;
        try {
          const price = param.point ? series.coordinateToPrice(param.point.y) : null;
          broadcastCrosshair(charts.current, id, param.time ?? null, price);
        } finally {
          syncing.current = false;
        }
      });
      // `layoutRef` is read at event time, so a sync switch flips without
      // resubscribing every chart.
      chart.timeScale().subscribeVisibleTimeRangeChange((range) => {
        if (!layoutRef.current.sync.range || syncing.current || !range) return;
        if (catchUp.current.delete(id)) {
          // First bars in this chart: `fitContent` already moved it, so put it
          // back where the user left the grid instead of taking over.
          const target = lastRange.current;
          if (!target) return;
          syncing.current = true;
          try {
            chart.timeScale().setVisibleRange(target);
          } catch {
            // No bars in that window yet; the next user pan syncs it.
          } finally {
            syncing.current = false;
          }
          return;
        }
        // Only a real gesture may move the others: a programmatic fit (data
        // load, symbol switch, replay focus) is not the grid's new view.
        if (!interacted.current.has(id)) return;
        lastRange.current = range;
        syncing.current = true;
        try {
          broadcastRange(charts.current, id, range);
        } finally {
          // `finally`, not just cleanup: a throw must not leave sync off until
          // a reload (the source can be a chart a cell just recreated).
          syncing.current = false;
        }
      });
    },
    [],
  );

  // Drop the instances of cells the layout no longer has.
  useEffect(() => {
    const live = new Set(layout.cells.map((cell) => cell.id));
    for (const id of charts.current.keys()) if (!live.has(id)) charts.current.delete(id);
  }, [layout]);

  // ── Commands: the layout size, the sync switches and the saved layouts ──
  const applyRef = useRef({ layout, stored, props, names: [] as string[] });
  useEffect(() => {
    applyRef.current = { layout, stored, props, names: store.layouts.map((l) => l.name) };
  });
  useEffect(() => {
    // `stored`, not the derived view: the primary's mirror must not be baked
    // into every cell's saved symbol.
    const setCount = (count: number) => {
      const { stored: current, props: base } = applyRef.current;
      replaceLayout(makeLayout(current.name, count, base.selectedSymbol, base.timeframe, current));
    };
    const nextLayout = () => {
      const { layout: current } = applyRef.current;
      setStore((prev) => {
        const at = prev.layouts.findIndex((entry) => entry.name === current.name);
        const next = prev.layouts[(at + 1) % prev.layouts.length]!;
        return { ...prev, active: next.name };
      });
    };
    const saveLayout = () => {
      const { stored: current, names } = applyRef.current;
      const name = globalThis.prompt?.("Layout name", current.name)?.trim();
      if (!name) return;
      // Enter on the current name is a plain save; a different existing name is
      // the one that clobbers.
      const clobbers = name !== current.name && names.includes(name);
      if (clobbers && !globalThis.confirm?.(`Replace layout "${name}"?`)) return;
      replaceLayout({ ...current, name });
    };
    const toggleSync = (key: SyncKey) => {
      const { stored: current } = applyRef.current;
      replaceLayout({ ...current, sync: { ...current.sync, [key]: !current.sync[key] } });
    };
    const commands = [
      ...[1, 2, 4, 6, 9, 16].map((count) => ({
        id: `chart.layout.${count}`,
        title: `Chart layout: ${count} ${count === 1 ? "chart" : "charts"}`,
        run: () => setCount(count),
      })),
      { id: "chart.layout.next", title: "Next saved chart layout", run: nextLayout },
      { id: "chart.layout.save", title: "Save chart layout as…", run: saveLayout },
      ...(["symbol", "interval", "crosshair", "range", "replay"] as SyncKey[]).map((key) => ({
        id: `chart.sync.${key}`,
        title: `Chart sync: ${key} ${layout.sync[key] ? "off" : "on"}`,
        // The replay cursor only exists while the terminal replays.
        enabled:
          key === "replay" ? () => Boolean(applyRef.current.props.isReplaying) : undefined,
        run: () => toggleSync(key),
      })),
    ];
    for (const command of commands) registerCommand(command);
    return () => {
      for (const command of commands) unregisterCommand(command.id);
    };
  }, [replaceLayout, layout.sync]);

  const columns = useMemo(() => layout.cols.length, [layout.cols]);

  return (
    <div
      className="relative grid h-full min-h-0 w-full gap-px bg-border/50"
      style={{
        gridTemplateColumns: fr(layout.cols),
        gridTemplateRows: fr(layout.rows),
      }}
    >
      {layout.cells.map((cell, index) => (
        <div
          key={cell.id}
          className="relative min-h-0 min-w-0"
          style={{
            gridColumn: `${cell.col + 1} / span ${cell.colSpan}`,
            gridRow: `${cell.row + 1} / span ${cell.rowSpan}`,
          }}
        >
          <CellView
            cell={cell}
            index={index}
            primary={index === 0}
            multi={layout.cells.length > 1 && columns > 1}
            sync={layout.sync}
            replaying={Boolean(props.isReplaying)}
            base={props}
            onSelect={onSelect}
            onChartReady={onChartReady}
            onUserInput={onUserInput}
          />
        </div>
      ))}
    </div>
  );
}

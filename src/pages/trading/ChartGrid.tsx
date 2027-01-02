import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import type { IChartApi, IRange, ISeriesApi, Time } from "lightweight-charts";
import { useChartDrawings } from "../../hooks/useChartDrawings.ts";
import { settingsSync } from "../../lib/settings-sync.ts";
import { registerCommand, unregisterCommand } from "../../lib/commands.ts";
import { safeStorage } from "../../lib/safe-storage.ts";
import { useCandles } from "../../services/queries.ts";
import { useAuthStore, useTradingStore } from "../../services/store.tsx";
import { broadcastCrosshair, broadcastRange, type SyncChart } from "./chart-sync.ts";
import { ChartPanel, type ChartPanelProps } from "./ChartPanel.tsx";
import {
  createDeltaBatcher,
  deleteLayout,
  fr,
  gutters,
  layoutsStorageKey,
  makeLayout,
  parseLayouts,
  renameLayout,
  serializeLayouts,
  resizeAxis,
  setCell as patchCell,
  syncTargets,
  TILINGS,
  type ChartLayout,
  type DeltaBatcher,
  type Gutter,
  type LayoutCell,
  type LayoutSync,
  type StoredLayouts,
  type SyncKey,
  type Tiling,
} from "./chart-layouts.ts";
import { TIMEFRAMES, type DrawingLine, type DrawingTool, type Timeframe } from "./constants.ts";
import { getPipDigits } from "./utils.ts";
import {
  applyLayoutAction,
  dispatchLayoutsChanged,
  LAYOUT_ACTION_EVENT,
  type LayoutActionDetail,
} from "./workspace-tabs.ts";

/**
 * The chart host (ROADMAP 61.7): 1 to 16 charts in a grid, each with its own
 * symbol and interval, plus per-layout sync of symbol, interval, crosshair and
 * visible range. The layout is data, saved by name and restored after reload.
 *
 * The primary cell (index 0) is the terminal's selected symbol, so the
 * watchlist and the toolbar keep working; the other cells hold their own view.
 */

const DEFAULT_LAYOUT = "default";

function settingsNamespace(workspace: string): string {
  return workspace === "trading" ? "layouts" : `layouts:${workspace}`;
}

function loadLayouts(
  base: ChartPanelProps,
  userId?: string,
  workspace = "trading",
  defaultSymbol?: string,
): StoredLayouts {
  // 69.5: the scoped local key is the synchronous cache — the settings
  // bootstrap writes the server's document back before the grid mounts, and a
  // stale in-memory cache must never shadow a newer local write. The sync
  // cache stands in only when the local cache has nothing.
  const local = parseLayouts(safeStorage.getItem(layoutsStorageKey(userId, workspace)));
  if (local) return local;
  const synced = settingsSync.cached(settingsNamespace(workspace))?.doc;
  const parsed = parseLayouts(synced !== undefined ? JSON.stringify(synced) : null);
  if (parsed) return parsed;
  return {
    active: DEFAULT_LAYOUT,
    layouts: [
      makeLayout(DEFAULT_LAYOUT, 1, defaultSymbol || base.selectedSymbol, base.timeframe),
    ],
  };
}

/**
 * The drawings half of `ChartPanelProps`, for one symbol (61.18). Every cell
 * showing that symbol gets the same instance — the same list, the same undo
 * stack — so a line drawn, moved or deleted in one cell is one act in all of
 * them. The drawing *tool* is the terminal's, not the symbol's, so it comes
 * from the base props in both cases.
 */
interface CellDrawingsApi {
  drawings: DrawingLine[];
  drawingTool: DrawingTool;
  onAddDrawing: (d: DrawingLine) => void;
  onUpdateDrawing?: (d: DrawingLine) => void;
  onUpdateDrawings?: (ds: DrawingLine[]) => void;
  onRemoveDrawing?: (id: string) => void;
  onRemoveDrawings?: (ids: string[]) => void;
  onDrawingToolSelect?: (t: DrawingTool) => void;
  onUndoDrawing?: () => void;
  onRedoDrawing?: () => void;
  onClearDrawings?: () => void;
}

/** The primary symbol's instance, which the terminal already owns. */
function baseDrawingsApi(props: ChartPanelProps): CellDrawingsApi {
  return {
    drawings: props.drawings,
    drawingTool: props.drawingTool,
    onAddDrawing: props.onAddDrawing,
    onUpdateDrawing: props.onUpdateDrawing,
    onUpdateDrawings: props.onUpdateDrawings,
    onRemoveDrawing: props.onRemoveDrawing,
    onRemoveDrawings: props.onRemoveDrawings,
    onDrawingToolSelect: props.onDrawingToolSelect,
    onUndoDrawing: props.onUndoDrawing,
    onRedoDrawing: props.onRedoDrawing,
    onClearDrawings: props.onClearDrawings,
  };
}

type CellViewProps = {
  cell: LayoutCell;
  index: number;
  primary: boolean;
  multi: boolean;
  sync: LayoutSync;
  replaying: boolean;
  base: ChartPanelProps;
  drawingsApi: CellDrawingsApi;
  onSelect: (index: number, patch: Partial<Pick<LayoutCell, "symbol" | "timeframe">>) => void;
  onChartReady: (
    cellId: string,
    chart: IChartApi,
    series: ISeriesApi<"Candlestick">,
    symbol: string,
  ) => void;
  onUserInput: (cellId: string) => void;
};

function CellView({
  cell,
  index,
  primary,
  multi,
  sync,
  replaying,
  base,
  drawingsApi,
  onSelect,
  onChartReady,
  onUserInput,
}: CellViewProps) {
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
      // The symbol comes from this render's cell, so a chart recreated for a
      // new symbol registers under it — a ref read at call time would lag a
      // commit behind (the parent's effects run after the child's).
      onChartReady(cell.id, chart, series, cell.symbol),
    [cell.id, cell.symbol, onChartReady],
  );
  return (
    <div
      className="relative min-h-0 min-w-0"
      style={{
        gridColumn: `${cell.col + 1} / span ${cell.colSpan}`,
        gridRow: `${cell.row + 1} / span ${cell.rowSpan}`,
      }}
    >
    {/* `h-full` matters: the chart is `h-full` of its parent, and a wrapper
        without a height collapses it to a couple of pixels. */}
    <div
      className="relative h-full min-h-0 min-w-0 overflow-hidden"
      // A pan/zoom by the pointer is the only thing that may move the other
      // cells; a cell that fits its own data on load must not drag them.
      onPointerDown={() => onUserInput(cell.id)}
      onWheel={() => onUserInput(cell.id)}
    >
      {multi && !primary && (
        <div className="absolute right-1 top-1 z-10 flex items-center gap-1 rounded-control bg-card/85 px-1 py-0.5 text-[10px] backdrop-blur-sm">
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
        // Drawings are per symbol (61.18): every cell showing this symbol
        // shares one instance, so a line drawn, moved or deleted in any of
        // them is one act everywhere. The tool itself is the terminal's.
        drawings={drawingsApi.drawings}
        drawingTool={drawingsApi.drawingTool}
        onAddDrawing={drawingsApi.onAddDrawing}
        onUpdateDrawing={drawingsApi.onUpdateDrawing}
        onUpdateDrawings={drawingsApi.onUpdateDrawings}
        onRemoveDrawing={drawingsApi.onRemoveDrawing}
        onRemoveDrawings={drawingsApi.onRemoveDrawings}
        onDrawingToolSelect={drawingsApi.onDrawingToolSelect}
        positions={primary ? base.positions : []}
        orders={primary ? base.orders : []}
        replayTradeEvents={primary ? base.replayTradeEvents : undefined}
        // With the replay switch on, the other cells stop painting the present
        // while the terminal replays: they hold their last fetched bar.
        liveCandle={
          primary ? base.liveCandle : sync.replay && replaying ? undefined : liveBar
        }
        // Every cell has a symbol bound, so drawings are editable everywhere
        // (61.18); the flag stays for a host that mounts a chart with none.
        drawingsEditable
        // A quick order is built from the *terminal's* selected symbol, so a
        // secondary cell offering it would place the primary's symbol at this
        // cell's price. Alerts and replay are the primary's too.
        onQuickOrder={primary ? base.onQuickOrder : undefined}
        onUndoDrawing={drawingsApi.onUndoDrawing}
        onRedoDrawing={drawingsApi.onRedoDrawing}
        onClearDrawings={drawingsApi.onClearDrawings}
        onClearIndicators={primary ? base.onClearIndicators : undefined}
      />
    </div>
    </div>
  );
}

/**
 * Every cell showing one non-primary symbol, sharing a single drawings
 * instance (61.18): created once per symbol, so edits and one undo entry are
 * the same in every cell that shows it, and another symbol's cell never sees
 * them. The primary symbol uses the terminal's own instance instead (above).
 */
function SymbolDrawingsGroup({
  symbol,
  cells,
  multi,
  sync,
  replaying,
  base,
  onSelect,
  onChartReady,
  onUserInput,
}: {
  symbol: string;
  cells: Array<{ cell: LayoutCell; index: number }>;
  multi: boolean;
  sync: LayoutSync;
  replaying: boolean;
  base: ChartPanelProps;
  onSelect: CellViewProps["onSelect"];
  onChartReady: CellViewProps["onChartReady"];
  onUserInput: CellViewProps["onUserInput"];
}) {
  // The timeframe only seeds the hook; a drawing's own `createdTf` is set by
  // the cell it was drawn in, and saving ignores the timeframe entirely.
  const drawings = useChartDrawings(symbol, cells[0]!.cell.timeframe);
  const drawingsApi: CellDrawingsApi = {
    drawings: drawings.drawings,
    drawingTool: base.drawingTool,
    onAddDrawing: drawings.addDrawing,
    onUpdateDrawing: drawings.updateDrawing,
    onUpdateDrawings: drawings.updateDrawings,
    onRemoveDrawing: drawings.removeDrawing,
    onRemoveDrawings: drawings.removeDrawings,
    onDrawingToolSelect: base.onDrawingToolSelect,
    onUndoDrawing: drawings.undo,
    onRedoDrawing: drawings.redo,
    onClearDrawings: drawings.clearDrawings,
  };
  return (
    <>
      {cells.map(({ cell, index }) => (
        <CellView
          key={cell.id}
          cell={cell}
          index={index}
          primary={false}
          multi={multi}
          sync={sync}
          replaying={replaying}
          base={base}
          drawingsApi={drawingsApi}
          onSelect={onSelect}
          onChartReady={onChartReady}
          onUserInput={onUserInput}
        />
      ))}
    </>
  );
}

/** A chart narrower or shorter than this cannot show a legend, so a drag stops
 *  here (61.8); the fraction floor in `resizeAxis` is only a backstop. */
const MIN_CELL_PX = 80;

/** A gutter between two cell edges: drag with the pointer, nudge with the
 *  arrow keys, never below the minimum (61.8). */
function Splitter({
  axis,
  index,
  offset,
  from,
  to,
  label,
  onResize,
  onDragStart,
  onDragEnd,
}: {
  axis: "x" | "y";
  index: number;
  offset: number;
  /** The segment along the other axis, in fractions of the container. */
  from: number;
  to: number;
  label: string;
  onResize: (index: number, delta: number, min: number) => void;
  /** The host pauses persisting the layout while a drag is running (61.18). */
  onDragStart?: () => void;
  onDragEnd?: () => void;
}) {
  const drag = useRef<{ last: number; size: number } | null>(null);
  const resizeRef = useRef(onResize);
  const minRef = useRef(0);
  // Latest resize handler, read by the batcher at frame time: the host passes
  // a fresh closure each render, and the batcher outlives all of them.
  useEffect(() => {
    resizeRef.current = onResize;
  });
  // One store write per frame (61.18): moves accumulate here and land once,
  // summed, on the next animation frame instead of repainting the grid on
  // every pointermove. Created on mount, after the first render's handlers
  // exist; a drag can only start from a mounted, painted splitter.
  const batcherRef = useRef<DeltaBatcher | null>(null);
  useEffect(() => {
    batcherRef.current = createDeltaBatcher((delta) => {
      resizeRef.current(index, delta, minRef.current);
    });
    return () => {
      batcherRef.current?.cancel();
      batcherRef.current = null;
    };
  }, [index]);
  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const parent = event.currentTarget.parentElement;
    if (!parent) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const box = parent.getBoundingClientRect();
    drag.current = {
      last: axis === "x" ? event.clientX : event.clientY,
      size: axis === "x" ? box.width : box.height,
    };
    minRef.current = MIN_CELL_PX / drag.current.size;
    onDragStart?.();
  };
  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || current.size <= 0) return;
    const now = axis === "x" ? event.clientX : event.clientY;
    if (now === current.last) return;
    batcherRef.current?.add((now - current.last) / current.size);
    current.last = now;
  };
  const stop = (event: ReactPointerEvent<HTMLDivElement>) => {
    // The tail of the drag lands before the host persists on pointer-up.
    batcherRef.current?.flush();
    onDragEnd?.();
    drag.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };
  const cancel = (event: ReactPointerEvent<HTMLDivElement>) => {
    batcherRef.current?.cancel();
    onDragEnd?.();
    drag.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const back = axis === "x" ? "ArrowLeft" : "ArrowUp";
    const forward = axis === "x" ? "ArrowRight" : "ArrowDown";
    if (event.key !== back && event.key !== forward) return;
    event.preventDefault();
    onResize(index, event.key === back ? -0.02 : 0.02, MIN_CELL_PX / 800);
  };
  return (
    <div
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-label={label}
      aria-valuenow={Math.round(offset * 100)}
      aria-valuemin={0}
      aria-valuemax={100}
      tabIndex={0}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={stop}
      onPointerCancel={cancel}
      onKeyDown={onKeyDown}
      className={
        axis === "x"
          ? "absolute z-20 w-1 -translate-x-1/2 cursor-col-resize touch-none hover:bg-primary/40 focus:bg-primary/60"
          : "absolute z-20 h-1 -translate-y-1/2 cursor-row-resize touch-none hover:bg-primary/40 focus:bg-primary/60"
      }
      // The gutter only spans the cells that share that edge, so dragging it
      // never resizes a cell from the inside.
      style={
        axis === "x"
          ? { left: `${offset * 100}%`, top: `${from * 100}%`, height: `${(to - from) * 100}%` }
          : { top: `${offset * 100}%`, left: `${from * 100}%`, width: `${(to - from) * 100}%` }
      }
    />
  );
}

interface SplitterSpec {
  key: string;
  axis: "x" | "y";
  /** The unit boundary it sits on, in the fractions of that axis. */
  index: number;
  offset: number;
  /** Its extent along the other axis, as fractions. */
  from: number;
  to: number;
  label: string;
}

const spanOf = (values: number[], from: number, to: number): number =>
  values.slice(from, to).reduce((sum, value) => sum + value, 0);

/** One splitter per draggable segment of every real cell edge (61.8). */
function splitters(layout: ChartLayout): SplitterSpec[] {
  const out: SplitterSpec[] = [];
  for (const axis of ["x", "y"] as const) {
    const along = axis === "x" ? layout.cols : layout.rows;
    const across = axis === "x" ? layout.rows : layout.cols;
    for (let index = 0; index < along.length - 1; index += 1) {
      const offset = spanOf(along, 0, index + 1);
      const segments: Gutter[] = gutters(layout.cells, axis, index);
      for (const segment of segments) {
        out.push({
          key: `${axis}${index}:${segment.from}`,
          axis,
          index,
          offset,
          from: spanOf(across, 0, segment.from),
          to: spanOf(across, 0, segment.to),
          // Name the charts, not the unit columns: in `master` one divider
          // moves chart 1.
          label: `Resize ${segment.before} and ${segment.after}`,
        });
      }
    }
  }
  return out;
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

interface ChartGridProps extends ChartPanelProps {
  /** 80.3: separate saved layouts per workspace (Terminal vs Lab). */
  workspace?: string;
  /** 80.5: symbol for a fresh Lab layout (from the connected sources). */
  defaultSymbol?: string;
}

export function ChartGrid(props: ChartGridProps) {
  const workspace = props.workspace ?? "trading";
  const userId = useAuthStore((state) => state.user?.id);
  const userIdRef = useRef(userId);
  const propsRef = useRef(props);
  useEffect(() => {
    userIdRef.current = userId;
    propsRef.current = props;
  }, [userId, props]);
  const [scopedStore, setScopedStore] = useState<{
    userId: string | undefined;
    store: StoredLayouts;
  }>(() => ({
    userId,
    store: loadLayouts(props, userId, workspace, props.defaultSymbol),
  }));
  const store =
    scopedStore.userId === userId
      ? scopedStore.store
      : loadLayouts(props, userId, workspace, props.defaultSymbol);
  const setStore = useCallback(
    (update: StoredLayouts | ((prev: StoredLayouts) => StoredLayouts)): void => {
      setScopedStore((previous) => {
        const currentUser = userIdRef.current;
        const base =
          previous.userId === currentUser
            ? previous.store
            : loadLayouts(
                propsRef.current,
                currentUser,
                workspace,
                propsRef.current.defaultSymbol,
              );
        const next = typeof update === "function" ? update(base) : update;
        return { userId: currentUser, store: next };
      });
    },
    [workspace],
  );
  // Switching users reloads that user's layouts and makes their document the
  // one the save effects persist next.
  useEffect(() => {
    if (scopedStore.userId === userId) return;
    setScopedStore({
      userId,
      store: loadLayouts(
        propsRef.current,
        userId,
        workspace,
        propsRef.current.defaultSymbol,
      ),
    });
  }, [scopedStore.userId, userId, workspace]);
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

  // A layout is data: every change is persisted, so a reload restores it —
  // except mid-drag (61.18): the splitter writes once per frame while the
  // pointer is down, and the layout is persisted when the drag ends.
  const draggingRef = useRef(false);
  useEffect(() => {
    if (scopedStore.userId !== userId) return;
    if (!draggingRef.current) {
      safeStorage.setItem(layoutsStorageKey(userId, workspace), serializeLayouts(store));
      // 69.5: the same change syncs to the account (debounced inside).
      settingsSync.save(settingsNamespace(workspace), store);
    }
    dispatchLayoutsChanged(workspace, store);
  }, [store, userId, scopedStore.userId, workspace]);
  useEffect(() => {
    const onAction = (event: Event) => {
      const detail = (event as CustomEvent<LayoutActionDetail>).detail;
      if (!detail || detail.workspace !== workspace) return;
      setStore((prev) => applyLayoutAction(prev, detail.action));
    };
    window.addEventListener(LAYOUT_ACTION_EVENT, onAction);
    return () => window.removeEventListener(LAYOUT_ACTION_EVENT, onAction);
  }, [setStore, workspace]);
  const onDragStart = useCallback(() => {
    draggingRef.current = true;
  }, []);
  // 69.8: another device's layout arrives as a settings event. The document
  // is applied unless this one is mid-drag; the save effect then writes the
  // same value back, which is a no-op.
  useEffect(
    () =>
      settingsSync.onSettingsChange((ns) => {
        if (ns !== settingsNamespace(workspace) || draggingRef.current) return;
        const doc = settingsSync.cached(settingsNamespace(workspace))?.doc;
        const remote = doc === undefined ? null : parseLayouts(JSON.stringify(doc));
        if (!remote) return;
        setStore((prev) =>
          JSON.stringify(prev) === JSON.stringify(remote) ? prev : remote,
        );
      }),
    [setStore, workspace],
  );

  const storeRef = useRef(store);
  useEffect(() => {
    storeRef.current = store;
  }, [store]);
  // Persist what the drag applied. The last frame may have landed before
  // pointer-up (no store change follows, so the effect above stays silent),
  // or the flush on pointer-up may carry a tail delta — the effect, now that
  // the flag is down, writes that one. Either way the saved layout is the
  // dragged one.
  const onDragEnd = useCallback(() => {
    draggingRef.current = false;
    const currentUser = userIdRef.current;
    safeStorage.setItem(layoutsStorageKey(currentUser, workspace), serializeLayouts(storeRef.current));
    // The save effect skipped every frame while the drag was live, and no
    // store change follows pointer-up: the account learns the layout here
    // (69.8), or the next start's bootstrap would put the old one back.
    settingsSync.save(settingsNamespace(workspace), storeRef.current);
  }, [workspace]);

  const replaceLayout = useCallback((next: ChartLayout) => {
    setStore((prev) => ({
      active: next.name,
      layouts: prev.layouts.some((entry) => entry.name === next.name)
        ? prev.layouts.map((entry) => (entry.name === next.name ? next : entry))
        : [...prev.layouts, next],
    }));
  }, [setStore]);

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
    [setStore],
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
    (id: string, chart: IChartApi, series: ISeriesApi<"Candlestick">, symbol: string) => {
      if (charts.current.get(id)?.chart === chart) return;
      // The symbol rides along so the crosshair fan-out can tell a cell on
      // another symbol from one on this one (61.18).
      charts.current.set(id, { chart, series, symbol });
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
      replaceLayout(
        makeLayout(
          current.name,
          count,
          base.selectedSymbol,
          base.timeframe,
          current.tiling ?? "grid",
          current,
        ),
      );
    };
    // A preset keeps the cell count and every cell's own view (61.8).
    const setTiling = (tiling: Tiling) => {
      const { stored: current, props: base } = applyRef.current;
      replaceLayout(
        makeLayout(
          current.name,
          current.cells.length,
          base.selectedSymbol,
          base.timeframe,
          tiling,
          current,
        ),
      );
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
    const renameActiveLayout = () => {
      const { stored: current, names } = applyRef.current;
      const from = globalThis.prompt?.("Layout to rename", current.name)?.trim();
      if (!from || !names.includes(from)) return;
      const name = globalThis.prompt?.("New layout name", from)?.trim();
      if (!name || name === from) return;
      if (names.includes(name) && !globalThis.confirm?.(`Replace layout "${name}"?`)) return;
      setStore((prev) => renameLayout(prev, from, name));
    };
    const deleteActiveLayout = () => {
      const { stored: current, names } = applyRef.current;
      const target = globalThis.prompt?.("Layout to delete", current.name)?.trim();
      if (!target || !names.includes(target)) return;
      if (!globalThis.confirm?.(`Delete layout "${target}"?`)) return;
      setStore((prev) => deleteLayout(prev, target));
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
      ...TILINGS.map((tiling) => ({
        id: `chart.tiling.${tiling}`,
        title: `Chart tiling: ${tiling}`,
        run: () => setTiling(tiling),
      })),
      { id: "chart.layout.next", title: "Next saved chart layout", run: nextLayout },
      { id: "chart.layout.save", title: "Save chart layout as…", run: saveLayout },
      { id: "chart.layout.rename", title: "Rename chart layout…", run: renameActiveLayout },
      {
        id: "chart.layout.delete",
        title: "Delete chart layout…",
        // The last saved layout has nowhere to fall back to.
        enabled: () => applyRef.current.names.length > 1,
        run: deleteActiveLayout,
      },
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
  }, [replaceLayout, layout.sync, setStore]);

  // A gutter drag changes the pair of unit fractions it sits between. The
  // splitter coalesces moves into one frame (61.18); this writes on that frame.
  const resize = useCallback((axis: "x" | "y", index: number, delta: number, min: number) => {
    setStore((prev) => {
      const current = prev.layouts.find((entry) => entry.name === prev.active);
      if (!current) return prev;
      const key = axis === "x" ? "cols" : "rows";
      const next: ChartLayout = { ...current, [key]: resizeAxis(current[key], index, delta, min) };
      return {
        active: next.name,
        layouts: prev.layouts.map((entry) => (entry.name === next.name ? next : entry)),
      };
    });
  }, [setStore]);

  // Cells grouped by symbol (61.18): one drawings instance per symbol, the
  // terminal's own for the primary one.
  const bySymbol = new Map<string, Array<{ cell: LayoutCell; index: number }>>();
  layout.cells.forEach((cell, index) => {
    const group = bySymbol.get(cell.symbol) ?? [];
    group.push({ cell, index });
    bySymbol.set(cell.symbol, group);
  });
  const primaryApi = baseDrawingsApi(props);

  return (
    <div
      className="relative grid h-full min-h-0 w-full gap-px bg-border/50"
      style={{
        gridTemplateColumns: fr(layout.cols),
        gridTemplateRows: fr(layout.rows),
      }}
    >
      {[...bySymbol.entries()].map(([symbol, cells]) =>
        symbol === selectedSymbol ? (
          cells.map(({ cell, index }) => (
            <CellView
              key={cell.id}
              cell={cell}
              index={index}
              primary={index === 0}
              multi={layout.cells.length > 1}
              sync={layout.sync}
              replaying={Boolean(props.isReplaying)}
              base={props}
              drawingsApi={primaryApi}
              onSelect={onSelect}
              onChartReady={onChartReady}
              onUserInput={onUserInput}
            />
          ))
        ) : (
          <SymbolDrawingsGroup
            key={symbol}
            symbol={symbol}
            cells={cells}
            multi={layout.cells.length > 1}
            sync={layout.sync}
            replaying={Boolean(props.isReplaying)}
            base={props}
            onSelect={onSelect}
            onChartReady={onChartReady}
            onUserInput={onUserInput}
          />
        ),
      )}
      {splitters(layout).map((splitter) => (
        <Splitter
          key={splitter.key}
          axis={splitter.axis}
          index={splitter.index}
          offset={splitter.offset}
          from={splitter.from}
          to={splitter.to}
          label={splitter.label}
          onResize={(i, d, min) => resize(splitter.axis, i, d, min)}
          onDragStart={onDragStart}
          onDragEnd={onDragEnd}
        />
      ))}
    </div>
  );
}

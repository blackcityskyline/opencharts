import type { DrawingLine, Timeframe } from "./constants.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";

/**
 * Chart layouts as data (docs/ROADMAP.md → 61.7): a grid of cells with their
 * sizes, each cell holding its own symbol and interval, plus the sync switches
 * that apply to that layout. Pure, so the layout maths is testable without a
 * chart.
 */

export type SyncKey = "symbol" | "interval" | "crosshair" | "range" | "replay";

export interface LayoutSync {
  symbol: boolean;
  interval: boolean;
  crosshair: boolean;
  range: boolean;
  replay: boolean;
}

export interface LayoutCell {
  /** Stable per cell, so a symbol follows the cell and not its index. */
  id: string;
  symbol: string;
  timeframe: Timeframe;
  /** Grid column/row the cell starts at (0-based) and how many it spans. */
  col: number;
  row: number;
  colSpan: number;
  rowSpan: number;
}

export interface ChartLayout {
  name: string;
  /** Column and row fractions, so a resize is data, not DOM. */
  cols: number[];
  rows: number[];
  cells: LayoutCell[];
  sync: LayoutSync;
  /** The preset the cells came from; a count change keeps it (61.8). */
  tiling?: Tiling;
  /** 80.3: the workspace tab's drawings and indicators at switch time. */
  drawings?: DrawingLine[];
  indicators?: IndicatorInstance[];
}

export type Tiling = "grid" | "dwindle" | "master" | "scroll";

export const TILINGS: Tiling[] = ["grid", "dwindle", "master", "scroll"];

/** One cell is the default; 16 is the roadmap's ceiling. */
export const MAX_CELLS = 16;
/** A unit column/row can be dragged down to this share of its even size. */
export const MIN_FRACTION = 0.15;

export const DEFAULT_SYNC: LayoutSync = {
  symbol: false,
  interval: false,
  crosshair: true,
  range: true,
  // Session replay is a terminal mode with one cursor, not a per-chart feed:
  // the grid can only honour it for the primary chart, so it is off.
  replay: false,
};

const TIMEFRAMES: Timeframe[] = ["1m", "5m", "15m", "30m", "1h", "4h", "1d", "1w"];

export function isTimeframe(value: string): value is Timeframe {
  return (TIMEFRAMES as string[]).includes(value);
}

/** `count` rounded into 1..16 cells, never zero. */
export function cellCount(count: number): number {
  return Math.min(MAX_CELLS, Math.max(1, Math.round(count)));
}

type Spot = { col: number; row: number; colSpan: number; rowSpan: number };

/**
 * A square-ish grid of exactly `count` cells: the last row shares the full
 * width between the cells it has, so there is no empty slot (5 cells are
 * 2 + 1 wide, 7 are 3 + 3 + 1 full-width).
 */
export function gridCells(count: number): Spot[] {
  const n = cellCount(count);
  const cols = Math.ceil(Math.sqrt(n));
  const rows = Math.ceil(n / cols);
  const cells: Spot[] = Array.from({ length: n }, (_, index) => ({
    col: index % cols,
    row: Math.floor(index / cols),
    colSpan: 1,
    rowSpan: 1,
  }));
  const lastRow = (rows - 1) * cols;
  const inLastRow = n - lastRow;
  const wide = Math.floor(cols / inLastRow);
  const extra = cols % inLastRow;
  let col = 0;
  for (let index = lastRow; index < n; index += 1) {
    const span = wide + (index - lastRow < extra ? 1 : 0);
    cells[index] = { col, row: rows - 1, colSpan: span, rowSpan: 1 };
    col += span;
  }
  return cells;
}

/**
 * Split a rectangle into exactly `count` rectangles that tile it with no gap
 * and no overlap (61.8): cut the longer side and share the count in halves, so
 * the parts stay balanced.
 */
function split(rect: Spot, count: number): Spot[] {
  if (count <= 1) return [rect];
  const alongCols = rect.colSpan >= rect.rowSpan;
  const first = Math.ceil(count / 2);
  if (alongCols && rect.colSpan >= 2) {
    const width = Math.max(1, Math.round((rect.colSpan * first) / count));
    const left = { ...rect, colSpan: Math.min(rect.colSpan - 1, width) };
    const right = {
      ...rect,
      col: rect.col + left.colSpan,
      colSpan: rect.colSpan - left.colSpan,
    };
    return [...split(left, first), ...split(right, count - first)];
  }
  if (rect.rowSpan >= 2) {
    const height = Math.max(1, Math.round((rect.rowSpan * first) / count));
    const top = { ...rect, rowSpan: Math.min(rect.rowSpan - 1, height) };
    const bottom = {
      ...rect,
      row: rect.row + top.rowSpan,
      rowSpan: rect.rowSpan - top.rowSpan,
    };
    return [...split(top, first), ...split(bottom, count - first)];
  }
  // A 1x1 rectangle cannot be split further; callers never ask for more.
  return [rect];
}

/**
 * The cells of a tiling (61.8). `grid` is the square-ish even grid, `dwindle`
 * halves the remaining space at every cut, `master` gives the first cell half
 * the room and stacks the rest beside it, `scroll` is one tall column.
 *
 * All three non-grid presets start from an 8x8 unit square so a split lands on
 * a whole unit; a layout's spans are absolute, so the fractions stay the
 * layout's own data.
 */
export function tilingCells(count: number, tiling: Tiling): Spot[] {
  const n = cellCount(count);
  if (tiling === "grid" || n === 1) return gridCells(n);
  if (tiling === "scroll") {
    return Array.from({ length: n }, (_, index) => ({
      col: 0,
      row: index,
      colSpan: 1,
      rowSpan: 1,
    }));
  }
  const base: Spot = { col: 0, row: 0, colSpan: 8, rowSpan: 8 };
  if (tiling === "master") {
    return [
      { col: 0, row: 0, colSpan: 4, rowSpan: 8 },
      ...split({ ...base, col: 4, colSpan: 4 }, n - 1),
    ];
  }
  return split(base, n);
}

/** Column/row fractions from integer spans: every unit column is equal. */
function even(parts: number): number[] {
  return Array.from({ length: parts }, () => 1 / parts);
}

function columnsOf(cells: Spot[]): number[] {
  return even(Math.max(...cells.map((cell) => cell.col + cell.colSpan), 1));
}

function rowsOf(cells: Spot[]): number[] {
  return even(Math.max(...cells.map((cell) => cell.row + cell.rowSpan), 1));
}

/** A layout of `count` cells for `symbol`, ready to render or persist. */
export function makeLayout(
  name: string,
  count: number,
  symbol: string,
  timeframe: Timeframe,
  tiling: Tiling = "grid",
  previous?: ChartLayout,
): ChartLayout {
  const spots = tilingCells(count, tiling);
  const kept = previous?.cells ?? [];
  return {
    name,
    cols: columnsOf(spots),
    rows: rowsOf(spots),
    cells: spots.map((spot, index) => {
      const old = kept[index];
      return {
        id: old?.id ?? `cell-${index + 1}`,
        // Changing the layout's shape keeps each chart's symbol (61.7): the
        // old cell at the same index keeps its view, a new cell starts on the
        // current one.
        symbol: old?.symbol ?? symbol,
        timeframe: old?.timeframe ?? timeframe,
        ...spot,
      };
    }),
    sync: previous?.sync ?? { ...DEFAULT_SYNC },
    tiling,
  };
}

/** Apply a per-cell symbol/interval; returns a new layout. */
export function setCell(
  layout: ChartLayout,
  index: number,
  patch: Partial<Pick<LayoutCell, "symbol" | "timeframe">>,
): ChartLayout {
  return {
    ...layout,
    cells: layout.cells.map((cell, i) => (i === index ? { ...cell, ...patch } : cell)),
  };
}

/**
 * Which cells a change on `index` should copy to: only itself unless the
 * layout's switch for that key is on, in which case the other cells too.
 */
export function syncTargets(layout: ChartLayout, key: SyncKey, index: number): number[] {
  if (!layout.sync[key]) return [index];
  return layout.cells.map((_, i) => i).filter((i) => i !== index);
}

/** One draggable piece of a gutter, in unit coordinates of the other axis. */
export interface Gutter {
  from: number;
  to: number;
  /** The cells either side of it, for the label and for the aria name. */
  before: string;
  after: string;
}

/**
 * The places a boundary can actually be dragged: the intersection of the two
 * cells that meet there. A cell that spans the boundary has no edge on it, but
 * its neighbour one row down can, so a boundary is a list of segments rather
 * than a yes/no (a 9-cell dwindle has a horizontal gutter beside its tall
 * cells, not across them).
 */
export function gutters(cells: LayoutCell[], axis: "x" | "y", boundary: number): Gutter[] {
  const start = axis === "x" ? "col" : "row";
  const span = axis === "x" ? "colSpan" : "rowSpan";
  const across = axis === "x" ? "row" : "col";
  const acrossSpan = axis === "x" ? "rowSpan" : "colSpan";
  const end = (cell: LayoutCell) => cell[across] + cell[acrossSpan];
  const left = cells.filter((cell) => cell[start] + cell[span] === boundary + 1);
  const right = cells.filter((cell) => cell[start] === boundary + 1);
  const out: Gutter[] = [];
  for (const a of left) {
    for (const b of right) {
      const from = Math.max(a[across], b[across]);
      const to = Math.min(end(a), end(b));
      if (to <= from) continue;
      const previous = out[out.length - 1];
      if (previous && previous.before === a.id && previous.after === b.id && previous.to === from) {
        previous.to = to;
        continue;
      }
      out.push({ from, to, before: a.id, after: b.id });
    }
  }
  return out.sort((a, b) => a.from - b.from);
}

/**
 * Drag a column/row gutter: the pair keeps its combined size and neither side
 * may shrink below the minimum, so a cell can never be dragged to nothing.
 */
export function resizeAxis(
  fractions: number[],
  divider: number,
  delta: number,
  min = MIN_FRACTION / fractions.length,
): number[] {
  const next = [...fractions];
  const second = divider + 1;
  if (divider < 0 || second >= next.length) return next;
  const total = next[divider]! + next[second]!;
  // A pixel floor is meaningless on a narrow window, where one unit is thinner
  // than it: a quarter of the pair keeps the gutter draggable there, and the
  // pair's own size keeps the tiling exact.
  const floor = Math.min(min, total / 4);
  // A pair already at the floor cannot be squeezed through this divider again;
  // `total` keeps the pair's size, so widening it would break the tiling.
  if (total <= floor * 2) return next;
  const left = Math.min(total - floor, Math.max(floor, next[divider]! + delta));
  next[divider] = left;
  next[second] = total - left;
  return next;
}

/** Column/row fractions as CSS `fr` values. */
export function fr(values: number[]): string {
  return values.map((value) => `${value.toFixed(4)}fr`).join(" ");
}

export const LAYOUTS_KEY = "oc_chart_layouts";

/** Device cache key for a user's layouts; anonymous/demo uses the legacy key. */
export function layoutsStorageKey(userId?: string | null, workspace = "trading"): string {
  const base = userId ? `${LAYOUTS_KEY}:${userId}` : LAYOUTS_KEY;
  return workspace === "trading" ? base : `${base}:${workspace}`;
}

export interface StoredLayouts {
  active: string;
  layouts: ChartLayout[];
}

const SYNC_KEYS: SyncKey[] = ["symbol", "interval", "crosshair", "range", "replay"];

const isFraction = (value: unknown): boolean =>
  typeof value === "number" && Number.isFinite(value) && value > 0;

const isSpan = (value: unknown): boolean => typeof value === "number" && Number.isInteger(value) && value >= 1;

/** A stored layout is only usable if it renders: see the checks below. */
function validLayout(value: unknown): value is ChartLayout {
  if (!value || typeof value !== "object") return false;
  const layout = value as Partial<ChartLayout>;
  if (typeof layout.name !== "string" || !layout.name) return false;
  if (!Array.isArray(layout.cols) || !layout.cols.every(isFraction)) return false;
  if (!Array.isArray(layout.rows) || !layout.rows.every(isFraction)) return false;
  const sync = layout.sync as Partial<LayoutSync> | undefined;
  // The sync object is dereferenced during render: a missing switch would
  // crash the terminal, so the type has to line up. Missing keys are filled
  // from the defaults when the layout is read, not rejected here.
  if (!sync || typeof sync !== "object") return false;
  if (!Array.isArray(layout.cells) || layout.cells.length === 0 || layout.cells.length > MAX_CELLS) {
    return false;
  }
  // An unknown preset is a newer build's, not a reason to lose the layout's
  // cells: `parseLayouts` falls back to grid below.
  const ids = new Set<string>();
  return layout.cells.every((cell) => {
    if (!cell || typeof cell !== "object") return false;
    if (typeof cell.id !== "string" || !cell.id || ids.has(cell.id)) return false;
    ids.add(cell.id);
    if (typeof cell.symbol !== "string" || !cell.symbol) return false;
    if (typeof cell.timeframe !== "string" || !isTimeframe(cell.timeframe)) return false;
    // Integer spans: a NaN or 0 span emits `gridColumn: "NaN / span NaN"` and
    // React auto-places every cell on top of the others.
    if (!isSpan(cell.colSpan) || !isSpan(cell.rowSpan)) return false;
    if (!Number.isInteger(cell.col) || !Number.isInteger(cell.row)) return false;
    if (cell.col < 0 || cell.row < 0) return false;
    return cell.col + cell.colSpan <= layout.cols!.length && cell.row + cell.rowSpan <= layout.rows!.length;
  });
}

/** Parse persisted layouts; a broken entry is dropped, not fatal. */
export function parseLayouts(raw: string | null): StoredLayouts | null {
  if (!raw) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object") return null;
  const { active, layouts } = parsed as { active?: unknown; layouts?: unknown };
  if (!Array.isArray(layouts)) return null;
  const valid = layouts.filter(validLayout).map((layout) => ({
    ...layout,
    // Old layouts predate the presets; the spans themselves are still valid.
    tiling:
      layout.tiling && TILINGS.includes(layout.tiling) ? layout.tiling : ("grid" as Tiling),
    // Filling beats rejecting: a key added in a later build must not throw
    // every saved layout away.
    sync: Object.fromEntries(
      SYNC_KEYS.map((key) => [key, typeof layout.sync[key] === "boolean" ? layout.sync[key] : DEFAULT_SYNC[key]]),
    ) as unknown as LayoutSync,
  }));
  if (valid.length === 0) return null;
  // Two layouts with one name would make `active` ambiguous and `replaceLayout`
  // rewrite both, so the first one wins.
  const unique = valid.filter(
    (layout, index) => valid.findIndex((entry) => entry.name === layout.name) === index,
  );
  const name =
    typeof active === "string" && unique.some((layout) => layout.name === active)
      ? active
      : unique[0]!.name;
  return { active: name, layouts: unique };
}

export function serializeLayouts(store: StoredLayouts): string {
  return JSON.stringify(store);
}

/**
 * Rename a saved layout (61.18). Renaming onto a name that already exists
 * replaces that layout, the same rule `Save layout as…` uses, so the store
 * never holds two layouts with one name. An empty or unchanged name, or a
 * name that is not saved, leaves the store untouched.
 */
export function renameLayout(store: StoredLayouts, from: string, to: string): StoredLayouts {
  const name = to.trim();
  if (!name || name === from) return store;
  if (!store.layouts.some((layout) => layout.name === from)) return store;
  return {
    active: store.active === from ? name : store.active,
    layouts: store.layouts
      .filter((layout) => layout.name !== name)
      .map((layout) => (layout.name === from ? { ...layout, name } : layout)),
  };
}

/**
 * Delete a saved layout (61.18). Deleting the active layout falls back to the
 * last single-chart layout, then to the first remaining one, so the terminal
 * always has somewhere to land. The last saved layout cannot be deleted into
 * an empty store: there would be nothing to render.
 */
export function deleteLayout(store: StoredLayouts, name: string): StoredLayouts {
  if (!store.layouts.some((layout) => layout.name === name)) return store;
  const layouts = store.layouts.filter((layout) => layout.name !== name);
  if (layouts.length === 0) return store;
  if (store.active !== name) return { active: store.active, layouts };
  const single = [...layouts].reverse().find((layout) => layout.cells.length === 1);
  return { active: (single ?? layouts[0]!).name, layouts };
}

/** Coalesces splitter drag deltas into at most one write per animation frame. */
export interface DeltaBatcher {
  add(delta: number): void;
  /** Apply the pending delta now (pointer-up): the tail of a drag is not lost. */
  flush(): void;
  /** Drop the pending delta without applying it (unmount, drag cancelled). */
  cancel(): void;
}

/**
 * One store write per frame during a splitter drag (61.18): pointer moves
 * arrive far faster than frames, and writing on every move repainted every
 * panel. Deltas accumulate and are handed over once, summed, on the next
 * frame; `flush` hands over immediately so the last piece of a drag still
 * lands before the layout is persisted on pointer-up.
 */
export function createDeltaBatcher(
  onDelta: (delta: number) => void,
  schedule: (cb: () => void) => number = (cb) => requestAnimationFrame(cb),
  unschedule: (id: number) => void = (id) => cancelAnimationFrame(id),
): DeltaBatcher {
  let sum = 0;
  let frameId: number | null = null;
  const emit = () => {
    frameId = null;
    const delta = sum;
    sum = 0;
    if (delta !== 0) onDelta(delta);
  };
  return {
    add(delta: number) {
      sum += delta;
      if (frameId === null) frameId = schedule(emit);
    },
    flush() {
      if (frameId === null) return;
      unschedule(frameId);
      emit();
    },
    cancel() {
      if (frameId !== null) unschedule(frameId);
      frameId = null;
      sum = 0;
    },
  };
}

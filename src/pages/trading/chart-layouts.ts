import type { Timeframe } from "./constants.ts";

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
}

/** One cell is the default; 16 is the roadmap's ceiling. */
export const MAX_CELLS = 16;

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
  previous?: ChartLayout,
): ChartLayout {
  const spots = gridCells(count);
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

/** Column/row fractions as CSS `fr` values. */
export function fr(values: number[]): string {
  return values.map((value) => `${value.toFixed(4)}fr`).join(" ");
}

export const LAYOUTS_KEY = "oc_chart_layouts";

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

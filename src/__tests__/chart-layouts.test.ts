import { describe, expect, it } from "vitest";
import {
  cellCount,
  DEFAULT_SYNC,
  gridCells,
  MAX_CELLS,
  makeLayout,
  gutters,
  MIN_FRACTION,
  resizeAxis,
  TILINGS,
  tilingCells,
  parseLayouts,
  serializeLayouts,
  syncTargets,
  type ChartLayout,
} from "@/pages/trading/chart-layouts";
import { broadcastCrosshair, broadcastRange, type SyncChart } from "@/pages/trading/chart-sync";

describe("chart layout data", () => {
  it("keeps each cell's symbol when the layout changes shape", () => {
    const two = makeLayout("two", 2, "EURUSD", "1m");
    const seen: ChartLayout = {
      ...two,
      cells: two.cells.map((cell, i) => ({
        ...cell,
        symbol: i === 0 ? "XAUUSD" : "BTCUSD",
        // Not the layout's interval, so a regression to a hard-coded "15m"
        // would show: the kept cells must stay on 15m, the new ones take 1m.
        timeframe: "15m",
      })),
    };
    const four = makeLayout("four", 4, "EURUSD", "1m", "grid", seen);
    expect(four.cells.map((cell) => cell.symbol)).toEqual([
      "XAUUSD",
      "BTCUSD",
      "EURUSD",
      "EURUSD",
    ]);
    expect(four.cells[0]!.id).toBe(two.cells[0]!.id);
    // A cell that did not exist before starts on the current interval too.
    expect(four.cells.map((cell) => cell.timeframe)).toEqual(["15m", "15m", "1m", "1m"]);
  });

  it("tiles every preset with no gap and no overlap", () => {
    const tiles = (count: number, tiling: (typeof TILINGS)[number]) => {
      const cells = tilingCells(count, tiling);
      const cols = Math.max(...cells.map((cell) => cell.col + cell.colSpan));
      const rows = Math.max(...cells.map((cell) => cell.row + cell.rowSpan));
      const covered = new Set<string>();
      let area = 0;
      for (const cell of cells) {
        area += cell.colSpan * cell.rowSpan;
        for (let x = cell.col; x < cell.col + cell.colSpan; x += 1) {
          for (let y = cell.row; y < cell.row + cell.rowSpan; y += 1) {
            expect(covered.has(`${x}:${y}`)).toBe(false);
            covered.add(`${x}:${y}`);
          }
        }
      }
      return { count: cells.length, cols, rows, area, covered: covered.size };
    };
    for (const tiling of TILINGS) {
      for (let count = 1; count <= MAX_CELLS; count += 1) {
        const result = tiles(count, tiling);
        expect(result.count).toBe(count);
        expect(result.area).toBe(result.cols * result.rows);
        expect(result.covered).toBe(result.cols * result.rows);
      }
    }
  });

  it("gives the master preset a big first cell and keeps its preset on a resize", () => {
    const master = makeLayout("desk", 4, "EURUSD", "1m", "master");
    expect(master.tiling).toBe("master");
    expect(master.cells[0]).toMatchObject({ col: 0, row: 0, colSpan: 4, rowSpan: 8 });
    expect(master.cells.length).toBe(4);
    // A count change keeps the preset the user picked.
    const more = makeLayout("desk", 6, "EURUSD", "1m", master.tiling, master);
    expect(more.tiling).toBe("master");
    expect(more.cells[0]!.colSpan).toBe(4);
  });

  it("loads a layout saved before the presets existed", () => {
    const old = makeLayout("desk", 3, "EURUSD", "1m");
    const { tiling: _preset, ...withoutPreset } = old;
    const parsed = parseLayouts(JSON.stringify({ active: "desk", layouts: [withoutPreset] }));
    expect(parsed?.layouts[0]!.tiling).toBe("grid");
    expect(parsed?.layouts[0]!.cells.length).toBe(3);
  });

  it("resizes a gutter without collapsing a cell", () => {
    const cols = [1 / 3, 1 / 3, 1 / 3];
    const dragged = resizeAxis(cols, 0, 0.1);
    expect(dragged[0]).toBeCloseTo(1 / 3 + 0.1);
    expect(dragged[0]! + dragged[1]!).toBeCloseTo(2 / 3);
    // Dragged far past the edge: the pair stops at the minimum, the third
    // column is untouched and the total still fills the grid.
    const squashed = resizeAxis(cols, 0, -5);
    expect(squashed[0]).toBeCloseTo(MIN_FRACTION / 3);
    expect(squashed[2]).toBeCloseTo(1 / 3);
    expect(squashed.reduce((sum, value) => sum + value, 0)).toBeCloseTo(1);
    // A gutter that does not exist is a no-op.
    expect(resizeAxis(cols, 5, 0.1)).toEqual(cols);
    // Dragged the other way, the neighbour inherits the floor, not zero.
    const pushed = resizeAxis(cols, 0, 5);
    expect(pushed[1]).toBeCloseTo(MIN_FRACTION / 3);
    expect(pushed[0]! + pushed[1]!).toBeCloseTo(2 / 3);
    // Two drags in a row cannot walk a unit below it either.
    const twice = resizeAxis(pushed, 0, -5);
    expect(twice[1]).toBeGreaterThanOrEqual(MIN_FRACTION / 3 - 1e-9);
    expect(twice.reduce((sum, value) => sum + value, 0)).toBeCloseTo(1);
  });

  it("only exposes gutters that are real cell edges", () => {
    const grid = makeLayout("grid", 2, "EURUSD", "1m").cells;
    expect(gutters(grid, "x", 0)).toEqual([
      { from: 0, to: 1, before: "cell-1", after: "cell-2" },
    ]);
    // In a two-cell master the left cell spans past the inner unit seams but
    // the divider at the middle is a real edge.
    const master = makeLayout("m", 2, "EURUSD", "1m", "master").cells;
    expect(gutters(master, "x", 0)).toEqual([]);
    expect(gutters(master, "x", 3)).toEqual([
      { from: 0, to: 8, before: "cell-1", after: "cell-2" },
    ]);
  });

  it("gives a nine-cell dwindle a horizontal gutter beside its tall cells", () => {
    // One cell spanning a boundary must not hide that boundary where its
    // neighbours do meet there.
    const cells = makeLayout("m", 9, "EURUSD", "1m", "dwindle").cells;
    const found = [1, 3, 5, 7].flatMap((index) => gutters(cells, "y", index));
    expect(found.length).toBeGreaterThan(0);
    // Nothing is offered inside a single cell.
    for (const gutter of found) {
      expect(gutter.to).toBeGreaterThan(gutter.from);
      expect(gutter.before).not.toBe(gutter.after);
    }
  });

  it("shapes the grid the way the counts imply", () => {
    const shape = (count: number) => {
      const cells = gridCells(count);
      return {
        cols: Math.max(...cells.map((cell) => cell.col + cell.colSpan)),
        rows: Math.max(...cells.map((cell) => cell.row + cell.rowSpan)),
        spans: cells.map((cell) => cell.colSpan),
      };
    };
    expect(shape(1)).toEqual({ cols: 1, rows: 1, spans: [1] });
    expect(shape(4)).toEqual({ cols: 2, rows: 2, spans: [1, 1, 1, 1] });
    // The last row shares the full width: 3 + 2 and 3 + 3 + 1.
    expect(shape(5)).toEqual({ cols: 3, rows: 2, spans: [1, 1, 1, 2, 1] });
    expect(shape(7)).toEqual({ cols: 3, rows: 3, spans: [1, 1, 1, 1, 1, 1, 3] });
    expect(shape(16)).toEqual({ cols: 4, rows: 4, spans: Array(16).fill(1) });
  });

  it("clamps the count to 1..16", () => {
    expect(cellCount(0)).toBe(1);
    expect(cellCount(99)).toBe(MAX_CELLS);
  });

  it("tiles 1..16 cells with no overlap and no gap", () => {
    for (let count = 1; count <= MAX_CELLS; count += 1) {
      const cells = gridCells(count);
      expect(cells).toHaveLength(count);
      const cols = Math.max(...cells.map((cell) => cell.col + cell.colSpan));
      const rows = Math.max(...cells.map((cell) => cell.row + cell.rowSpan));
      expect(cells.reduce((sum, cell) => sum + cell.colSpan * cell.rowSpan, 0)).toBe(
        cols * rows,
      );
      const seen = new Set<string>();
      for (const cell of cells) {
        for (let c = cell.col; c < cell.col + cell.colSpan; c += 1) {
          for (let r = cell.row; r < cell.row + cell.rowSpan; r += 1) {
            const key = `${c}:${r}`;
            expect(seen.has(key)).toBe(false);
            seen.add(key);
          }
        }
      }
      expect(seen.size).toBe(cols * rows);
    }
  });

  it("restores a saved layout after a reload", () => {
    const layout = makeLayout("desk", 4, "EURUSD", "15m");
    const stored = serializeLayouts({ active: "desk", layouts: [layout] });
    const parsed = parseLayouts(stored);
    expect(parsed).toEqual({ active: "desk", layouts: [layout] });
  });

  it("rejects a broken stored layout but keeps the good ones", () => {
    const good = makeLayout("desk", 2, "EURUSD", "1m");
    const raw = serializeLayouts({
      active: "missing",
      layouts: [good, { name: "broken", cols: [1], rows: [1], cells: [] } as unknown as ChartLayout],
    });
    const parsed = parseLayouts(raw);
    expect(parsed?.layouts.map((layout) => layout.name)).toEqual(["desk"]);
    // A name that no longer exists falls back to the first saved layout.
    expect(parsed?.active).toBe("desk");
    expect(parseLayouts("{not json")).toBeNull();
  });

  it("drops a layout that would not render", () => {
    const good = makeLayout("desk", 2, "EURUSD", "1m");
    const broken = (patch: object) => ({ ...good, ...patch }) as ChartLayout;
    const cases = [
      // `viewOf` dereferences sync during render.
      broken({ sync: undefined }),
      // A NaN span emits `gridColumn: "NaN / span NaN"`.
      broken({ cells: [{ ...good.cells[0]!, colSpan: Number.NaN }, good.cells[1]!] }),
      broken({ cells: [{ ...good.cells[0]!, rowSpan: 0 }, good.cells[1]!] }),
      // Duplicate ids collide in React keys and the chart map.
      broken({ cells: [good.cells[0]!, good.cells[0]!] }),
      // A span that runs past the declared columns.
      broken({ cells: [{ ...good.cells[0]!, colSpan: 5 }, good.cells[1]!] }),
    ];
    for (const layout of cases) {
      const raw = serializeLayouts({ active: "desk", layouts: [layout] });
      expect(parseLayouts(raw)).toBeNull();
    }
  });

  it("syncs only the switches the layout enables", () => {
    const layout = makeLayout("desk", 3, "EURUSD", "1m");
    expect(layout.sync).toEqual(DEFAULT_SYNC);
    // Replay is a terminal mode with one cursor, so it is not synced.
    expect(layout.sync.replay).toBe(false);
    expect(syncTargets(layout, "crosshair", 0)).toEqual([1, 2]);
    expect(syncTargets(layout, "symbol", 0)).toEqual([0]);
    const off = { ...layout, sync: { ...layout.sync, crosshair: false } };
    expect(syncTargets(off, "crosshair", 1)).toEqual([1]);
  });
});

describe("crosshair and range sync", () => {
  function fake(width = 400) {
    const calls = {
      crosshair: [] as Array<{ price: number; time: unknown }>,
      cleared: 0,
      range: [] as unknown[],
    };
    const chart = {
      setCrosshairPosition: (price: number, time: unknown) => calls.crosshair.push({ price, time }),
      clearCrosshairPosition: () => {
        calls.cleared += 1;
      },
      timeScale: () => ({
        width: () => width,
        setVisibleRange: (range: unknown) => calls.range.push(range),
      }),
    };
    return { entry: { chart, series: {} } as unknown as SyncChart, calls };
  }

  it("moves the crosshair in every other chart, never the source", () => {
    const a = fake();
    const b = fake();
    const charts = new Map([
      ["a", a.entry],
      ["b", b.entry],
    ]);
    broadcastCrosshair(charts, "a", 1_700_000_000 as never, 1.2345);
    expect(a.calls.crosshair).toEqual([]);
    expect(b.calls.crosshair).toEqual([{ price: 1.2345, time: 1_700_000_000 }]);
    broadcastCrosshair(charts, "a", null, null);
    expect(b.calls.cleared).toBe(1);
  });

  it("moves the other charts to the source's time range", () => {
    const a = fake();
    const b = fake();
    const hidden = fake(0);
    const charts = new Map([
      ["a", a.entry],
      ["b", b.entry],
      ["hidden", hidden.entry],
    ]);
    // A time range, so cells on other intervals land on the same dates.
    const range = { from: 1_700_000_000 as never, to: 1_700_003_600 as never };
    broadcastRange(charts, "a", range);
    expect(b.calls.range).toEqual([range]);
    // The source does not echo to itself and a chart without width is skipped.
    expect(a.calls.range).toEqual([]);
    expect(hidden.calls.range).toEqual([]);
    broadcastRange(charts, "a", null);
    expect(hidden.calls.range).toEqual([]);
    expect(a.calls.range).toEqual([]);
  });
});

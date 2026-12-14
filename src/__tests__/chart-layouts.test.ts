import { describe, expect, it } from "vitest";
import {
  cellCount,
  DEFAULT_SYNC,
  gridCells,
  MAX_CELLS,
  makeLayout,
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
    const four = makeLayout("four", 4, "EURUSD", "1m", seen);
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

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { useChartDrawings } from "@/hooks/useChartDrawings";
import { listCommands } from "@/lib/commands";
import { safeStorage } from "@/lib/safe-storage";
import type { DrawingLine } from "@/pages/trading/constants";
import { api } from "@/services/api";
import { useAuthStore } from "@/services/store.tsx";

// The real ChartPanel needs a canvas; the grid's contract is which props each
// cell gets, so the panel is replaced by a probe that renders them.
vi.mock("@/pages/trading/ChartPanel.tsx", () => ({
  ChartPanel: (props: {
    selectedSymbol: string;
    drawings: DrawingLine[];
    drawingTool: string;
    drawingsEditable?: boolean;
    onAddDrawing: (d: DrawingLine) => void;
    onUndoDrawing?: () => void;
  }) => (
    <div data-testid="cell" data-symbol={props.selectedSymbol}>
      <span data-testid="drawings">{props.drawings.map((d) => d.id).join(",")}</span>
      <span data-testid="editable">{String(props.drawingsEditable ?? true)}</span>
      <span data-testid="tool">{props.drawingTool}</span>
      <button
        onClick={() =>
          props.onAddDrawing({
            id: `cell-${props.drawings.length + 1}`,
            type: "horizontal",
            price: 1,
            color: "#2196F3",
          })
        }
      >
        add
      </button>
      <button onClick={() => props.onUndoDrawing?.()}>undo</button>
    </div>
  ),
}));

vi.mock("@/services/queries.ts", () => ({
  useCandles: () => ({ data: [] }),
}));

import { ChartGrid } from "@/pages/trading/ChartGrid";
import {
  LAYOUTS_KEY,
  makeLayout,
  serializeLayouts,
  type ChartLayout,
  type StoredLayouts,
} from "@/pages/trading/chart-layouts";
import type { ChartPanelProps } from "@/pages/trading/ChartPanel";

const line = (id: string): DrawingLine => ({
  id,
  type: "horizontal",
  price: 1,
  color: "#2196F3",
});

function layoutWith(symbols: string[]): ChartLayout {
  const layout = makeLayout("desk", symbols.length, "EURUSD", "1m");
  return {
    ...layout,
    cells: layout.cells.map((cell, i) => ({ ...cell, symbol: symbols[i]! })),
  };
}

function seed(store: StoredLayouts) {
  safeStorage.setItem(LAYOUTS_KEY, serializeLayouts(store));
}

// The harness mirrors TradingPage: the terminal's own hook instance feeds the
// grid's base props for the selected symbol.
function Harness({ selectedSymbol = "EURUSD", defaultSymbol }: { selectedSymbol?: string; defaultSymbol?: string }) {
  const d = useChartDrawings(selectedSymbol, "1m");
  const props: ChartPanelProps = {
    candles: [],
    selectedSymbol,
    timeframe: "1m",
    isDark: true,
    activeIndicators: [],
    drawingTool: "trendline",
    drawings: d.drawings,
    onAddDrawing: d.addDrawing,
    onUpdateDrawing: d.updateDrawing,
    onUpdateDrawings: d.updateDrawings,
    onRemoveDrawing: d.removeDrawing,
    onRemoveDrawings: d.removeDrawings,
    onUndoDrawing: d.undo,
    onRedoDrawing: d.redo,
    onClearDrawings: d.clearDrawings,
    positions: [],
    orders: [],
    pipDigits: 5,
  };
  const grid = <ChartGrid {...props} />;
  return defaultSymbol ? (
    <ChartGrid {...props} workspace="lab" defaultSymbol={defaultSymbol} />
  ) : (
    grid
  );
}

const cells = () => screen.getAllByTestId("cell");
const drawingsOf = (cell: HTMLElement) => within(cell).getByTestId("drawings").textContent;

beforeAll(() => {
  // jsdom has no pointer capture; the splitter only needs it to not throw.
  HTMLElement.prototype.setPointerCapture = vi.fn();
  HTMLElement.prototype.releasePointerCapture = vi.fn();
  HTMLElement.prototype.hasPointerCapture = vi.fn(() => true);
});

describe("chart grid drawings per symbol (61.18)", () => {
  beforeEach(() => {
    safeStorage.removeItem(LAYOUTS_KEY);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u1`);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u2`);
    useAuthStore.setState({ user: null });
    vi.spyOn(api.chartDrawings, "list").mockImplementation(async (symbol: string) =>
      symbol === "EURUSD" ? [line("e1")] : [line("g1")],
    );
    vi.spyOn(api.chartDrawings, "save").mockResolvedValue({ saved: true });
    vi.spyOn(api.chartDrawings, "saveMany").mockResolvedValue({ saved: true });
    vi.spyOn(api.chartDrawings, "remove").mockResolvedValue({ deleted: true });
    vi.spyOn(api.chartDrawings, "removeMany").mockResolvedValue({ deleted: true });
    vi.spyOn(api.chartDrawings, "clear").mockResolvedValue({ cleared: true });
  });

  afterEach(() => {
    useAuthStore.setState({ user: null });
    safeStorage.removeItem(`${LAYOUTS_KEY}:u1`);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u2`);
    vi.restoreAllMocks();
  });

  it("shares one drawings list per symbol across its cells, and no other symbol's", async () => {
    const layout = layoutWith(["EURUSD", "EURUSD", "GBPUSD", "GBPUSD"]);
    seed({ active: "desk", layouts: [layout] });
    render(<Harness />);

    await waitFor(() => expect(cells()).toHaveLength(4));
    await waitFor(() => expect(drawingsOf(cells()[0]!)).toBe("e1"));
    // The second EURUSD cell (another interval) shows the same list, editable.
    expect(drawingsOf(cells()[1]!)).toBe("e1");
    expect(drawingsOf(cells()[2]!)).toBe("g1");
    expect(drawingsOf(cells()[3]!)).toBe("g1");
    for (const cell of cells()) {
      expect(within(cell).getByTestId("editable").textContent).toBe("true");
      expect(within(cell).getByTestId("tool").textContent).toBe("trendline");
    }

    // A drawing made in the second EURUSD cell appears in the first at once,
    // and never in the GBPUSD cells.
    fireEvent.click(within(cells()[1]!).getByText("add"));
    await waitFor(() => expect(drawingsOf(cells()[0]!)).toContain("cell-2"));
    expect(drawingsOf(cells()[1]!)).toContain("cell-2");
    expect(drawingsOf(cells()[2]!)).toBe("g1");
    expect(drawingsOf(cells()[3]!)).toBe("g1");

    // One undo in that cell restores both cells in one step.
    fireEvent.click(within(cells()[1]!).getByText("undo"));
    await waitFor(() => expect(drawingsOf(cells()[0]!)).toBe("e1"));
    expect(drawingsOf(cells()[1]!)).toBe("e1");

    // The two GBPUSD cells share their own instance the same way: an add in
    // the fourth is visible in the third, one undo removes it from both.
    fireEvent.click(within(cells()[3]!).getByText("add"));
    await waitFor(() => expect(drawingsOf(cells()[2]!)).toContain("cell-2"));
    expect(drawingsOf(cells()[3]!)).toContain("cell-2");
    expect(drawingsOf(cells()[0]!)).toBe("e1");
    fireEvent.click(within(cells()[3]!).getByText("undo"));
    await waitFor(() => expect(drawingsOf(cells()[2]!)).toBe("g1"));
    expect(drawingsOf(cells()[3]!)).toBe("g1");
  });

  it("renames and deletes layouts from the command palette", async () => {
    seed({
      active: "desk",
      layouts: [layoutWith(["EURUSD", "EURUSD", "GBPUSD"]), makeLayout("solo", 1, "EURUSD", "1m")],
    });
    render(<Harness />);
    await waitFor(() => expect(cells()).toHaveLength(3));

    const saved = () =>
      JSON.parse(safeStorage.getItem(LAYOUTS_KEY)!) as StoredLayouts;

    vi.spyOn(globalThis, "prompt")
      .mockReturnValueOnce("desk")
      .mockReturnValueOnce("renamed");
    act(() => {
      listCommands().find((c) => c.id === "chart.layout.rename")!.run();
    });
    await waitFor(() => expect(saved().active).toBe("renamed"));
    expect(saved().layouts.map((l) => l.name)).toEqual(["renamed", "solo"]);

    vi.spyOn(globalThis, "prompt").mockReturnValue("renamed");
    vi.spyOn(globalThis, "confirm").mockReturnValue(true);
    act(() => {
      listCommands().find((c) => c.id === "chart.layout.delete")!.run();
    });
    await waitFor(() => expect(saved().layouts.map((l) => l.name)).toEqual(["solo"]));
    // Deleting the active layout lands on the single-chart one.
    expect(saved().active).toBe("solo");
  });

  it("persists a splitter drag on pointer-up, not on every move", async () => {
    seed({ active: "desk", layouts: [layoutWith(["EURUSD", "EURUSD"])] });
    const setItem = vi.spyOn(safeStorage, "setItem");
    const view = render(<Harness />);
    await waitFor(() => expect(cells()).toHaveLength(2));

    const separator = screen.getByLabelText("Resize cell-1 and cell-2");
    const grid = separator.parentElement!;
    grid.getBoundingClientRect = () =>
      ({ width: 1000, height: 800, top: 0, left: 0, right: 1000, bottom: 800 }) as DOMRect;

    const layoutWrites = () =>
      setItem.mock.calls.filter(([key]) => key === LAYOUTS_KEY);
    setItem.mockClear();

    // fireEvent's pointer events lose their coordinates in this jsdom; a
    // dispatched MouseEvent named pointer* carries them to React's listener.
    const pointer = (type: string, clientX: number) =>
      separator.dispatchEvent(
        new MouseEvent(type, { button: 0, clientX, bubbles: true, cancelable: true }),
      );
    pointer("pointerdown", 500);
    pointer("pointermove", 560);
    pointer("pointermove", 620);
    // Wait for one frame so the batcher applies the moves mid-drag; the host
    // must still withhold persistence until pointer-up.
    await act(async () => {
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(layoutWrites()).toHaveLength(0);

    pointer("pointerup", 620);
    await waitFor(() => expect(layoutWrites().length).toBeGreaterThan(0));
    const persisted = JSON.parse(layoutWrites().at(-1)![1]) as StoredLayouts;
    const cols = persisted.layouts[0]!.cols;
    expect(cols[0]!).toBeGreaterThan(0.5);
    expect(cols[0]! + cols[1]!).toBeCloseTo(1);
    view.unmount();
  });
});

describe("lab first run default symbol (80.5)", () => {
  beforeEach(() => {
    useAuthStore.setState({ user: null });
    safeStorage.removeItem(`${LAYOUTS_KEY}:lab`);
    vi.spyOn(api.chartDrawings, "list").mockResolvedValue([]);
  });

  afterEach(() => {
    safeStorage.removeItem(`${LAYOUTS_KEY}:lab`);
    vi.restoreAllMocks();
  });

  it("seeds a fresh Lab layout on the preferred source symbol, not the arbitrary selected one", async () => {
    render(<Harness selectedSymbol="0001.HK" defaultSymbol="EURUSD" />);
    await waitFor(() => expect(cells()).toHaveLength(1));
    const saved = JSON.parse(
      safeStorage.getItem(`${LAYOUTS_KEY}:lab`)!,
    ) as StoredLayouts;
    expect(saved.layouts[0]?.cells[0]?.symbol).toBe("EURUSD");
  });

  it("keeps an explicit saved Lab layout instead of overriding it", async () => {
    const saved = { active: "desk", layouts: [layoutWith(["GBPUSD"])] };
    safeStorage.setItem(`${LAYOUTS_KEY}:lab`, serializeLayouts(saved));
    render(<Harness selectedSymbol="0001.HK" defaultSymbol="EURUSD" />);
    await waitFor(() => expect(cells()).toHaveLength(1));
    const stored = JSON.parse(
      safeStorage.getItem(`${LAYOUTS_KEY}:lab`)!,
    ) as StoredLayouts;
    expect(stored.layouts[0]?.cells[0]?.symbol).toBe("GBPUSD");
  });
});

describe("chart grid layout scope", () => {
  beforeEach(() => {
    useAuthStore.setState({ user: null });
    safeStorage.removeItem(LAYOUTS_KEY);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u1`);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u2`);
    vi.spyOn(api.chartDrawings, "list").mockResolvedValue([]);
  });

  afterEach(() => {
    useAuthStore.setState({ user: null });
    safeStorage.removeItem(LAYOUTS_KEY);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u1`);
    safeStorage.removeItem(`${LAYOUTS_KEY}:u2`);
    vi.restoreAllMocks();
  });

  it("keeps each signed-in user's layouts separate", async () => {
    const u1 = layoutWith(["EURUSD", "GBPUSD"]);
    const u2 = { ...layoutWith(["EURUSD", "GBPUSD", "USDJPY"]), name: "two" };
    safeStorage.setItem(
      `${LAYOUTS_KEY}:u1`,
      serializeLayouts({ active: "desk", layouts: [u1] }),
    );
    safeStorage.setItem(`${LAYOUTS_KEY}:u2`, serializeLayouts({ active: "two", layouts: [u2] }));
    useAuthStore.setState({ user: { id: "u1" } as never });

    const view = render(<Harness />);
    await waitFor(() => expect(cells()).toHaveLength(2));
    expect(cells()[1]).toHaveAttribute("data-symbol", "GBPUSD");
    expect(safeStorage.getItem(LAYOUTS_KEY)).toBeNull();
    expect(JSON.parse(safeStorage.getItem(`${LAYOUTS_KEY}:u1`)!).active).toBe("desk");

    act(() => {
      useAuthStore.setState({ user: { id: "u2" } as never });
    });
    await waitFor(() => expect(cells()).toHaveLength(3));
    expect(cells()[2]).toHaveAttribute("data-symbol", "USDJPY");
    expect(JSON.parse(safeStorage.getItem(`${LAYOUTS_KEY}:u1`)!).active).toBe("desk");
    expect(JSON.parse(safeStorage.getItem(`${LAYOUTS_KEY}:u2`)!).active).toBe("two");
    view.unmount();
  });
});

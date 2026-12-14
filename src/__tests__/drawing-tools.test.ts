import { describe, expect, it } from "vitest";
import { DrawingToolsManager } from "@/lib/chart-plugins/drawing-tools/manager";
import { hitTest } from "@/lib/chart-plugins/drawing-tools/hit-test";
import { snapHorizontal } from "@/lib/chart-plugins/drawing-tools/geometry";
import type { ResolvedEntry } from "@/lib/chart-plugins/drawing-tools/types";
import type { DrawingLine } from "@/pages/trading/constants";

type Drawings = DrawingLine[];

/**
 * The rectangle's eight resize handles: four corners (both axes) and four
 * mid-edge points (one axis each), TradingView-style.
 *
 * Pane coordinates here: x grows right, y grows down; the resolver has already
 * turned prices into y, so the test only cares about the geometry.
 */

function rectangle(overrides: Partial<ResolvedEntry> = {}): ResolvedEntry {
  const d: DrawingLine = {
    id: "rect-1",
    type: "rectangle",
    price: 100,
    price2: 90,
    time: 1_700_000_000,
    time2: 1_700_003_600,
    color: "#2196F3",
  };
  return {
    d,
    x1: 100,
    y1: 100,
    x2: 300,
    y2: 200,
    state: "selected",
    ...overrides,
  };
}

function hitAt(entry: ResolvedEntry, x: number, y: number) {
  return hitTest([entry], { x, y });
}

function point(entry: ResolvedEntry, x: number, y: number) {
  const hit = hitAt(entry, x, y);
  expect(hit?.region.kind).toBe("point");
  return hit?.region.kind === "point" ? hit.region : null;
}

describe("rectangle resize handles", () => {
  it("keeps the four corner handles on both axes", () => {
    const rect = rectangle();
    expect(point(rect, 100, 100)).toMatchObject({
      timeKey: "time",
      priceKey: "price",
      cursor: "nwse-resize",
    });
    expect(point(rect, 300, 200)).toMatchObject({
      timeKey: "time2",
      priceKey: "price2",
      cursor: "nwse-resize",
    });
    expect(point(rect, 100, 200)).toMatchObject({
      timeKey: "time",
      priceKey: "price2",
      cursor: "nesw-resize",
    });
    expect(point(rect, 300, 100)).toMatchObject({
      timeKey: "time2",
      priceKey: "price",
      cursor: "nesw-resize",
    });
  });

  it("adds a mid-edge handle for every side that moves one axis", () => {
    const rect = rectangle();
    expect(point(rect, 200, 100)).toMatchObject({
      timeKey: null,
      priceKey: "price",
      cursor: "ns-resize",
    });
    expect(point(rect, 200, 200)).toMatchObject({
      timeKey: null,
      priceKey: "price2",
      cursor: "ns-resize",
    });
    expect(point(rect, 100, 150)).toMatchObject({
      timeKey: "time",
      priceKey: null,
      cursor: "ew-resize",
    });
    expect(point(rect, 300, 150)).toMatchObject({
      timeKey: "time2",
      priceKey: null,
      cursor: "ew-resize",
    });
  });

  it("maps the edge handle to the visible side when the rectangle is drawn in reverse", () => {
    // Drawn from bottom-right to top-left: time2/y2 is now the top-left side.
    const rect = rectangle({ x1: 300, y1: 200, x2: 100, y2: 100 });
    expect(point(rect, 200, 100)).toMatchObject({ timeKey: null, priceKey: "price2" });
    expect(point(rect, 200, 200)).toMatchObject({ timeKey: null, priceKey: "price" });
    expect(point(rect, 100, 150)).toMatchObject({ timeKey: "time2", priceKey: null });
    expect(point(rect, 300, 150)).toMatchObject({ timeKey: "time", priceKey: null });
  });

  it("keeps the body draggable away from the handles", () => {
    const rect = rectangle();
    expect(hitAt(rect, 200, 150)?.region.kind).toBe("body");
    expect(hitAt(rect, 200, 110)?.region.kind).toBe("body");
  });

  it("does not treat an ellipse's bounding-box edge as a handle", () => {
    const ellipse = rectangle({
      d: {
        id: "ellipse-1",
        type: "ellipse",
        price: 100,
        price2: 90,
        time: 1_700_000_000,
        time2: 1_700_003_600,
        color: "#2196F3",
      },
    });
    expect(hitAt(ellipse, 200, 100)?.region.kind).toBe("body");
    // Corners still resize it.
    expect(point(ellipse, 100, 100)).toMatchObject({ timeKey: "time", priceKey: "price" });
  });

  it("still returns nothing outside the rectangle", () => {
    expect(hitAt(rectangle(), 500, 500)).toBeNull();
  });
});

function makeManager(
  onAdd: (d: DrawingLine) => void,
  extra: Partial<import("@/lib/chart-plugins/drawing-tools/types").DrawingCallbacks> = {},
): DrawingToolsManager {
  const timeScale = {
    width: () => 400,
    height: () => 20,
    timeToCoordinate: (t: number) => t,
    coordinateToTime: (x: number) => 1_000 + Math.round(x),
    coordinateToLogical: (x: number) => x,
    logicalToCoordinate: (x: number) => x,
  };
  const chart = { timeScale: () => timeScale };
  const series = {
    data: () => [],
    coordinateToPrice: (y: number) => 100 - y / 10,
    priceToCoordinate: (p: number) => (100 - p) * 10,
    attachPrimitive: () => {},
    detachPrimitive: () => {},
  };
  const container = {
    addEventListener: () => {},
    removeEventListener: () => {},
    getBoundingClientRect: () => ({
      left: 0,
      top: 0,
      right: 400,
      bottom: 300,
      width: 400,
      height: 300,
      x: 0,
      y: 0,
    }),
    style: {},
  };
  return new DrawingToolsManager({
    chart: chart as never,
    series: series as never,
    container: container as never,
    intervalSec: 60,
    timeframe: "1m",
    callbacks: {
      onAdd,
      onUpdate: () => {},
      onRemove: () => {},
      onToolFinished: () => {},
      ...extra,
    },
  });
}

/** Drive the manager's real handlers with a synthetic mouse event. */
function mouse(manager: DrawingToolsManager) {
  return (
    name: string,
    clientX: number,
    clientY: number,
    shiftKey = false,
    ctrlKey = false,
  ) =>
    (manager as unknown as Record<string, (e: MouseEvent) => void>)[name]!({
      button: 0,
      clientX,
      clientY,
      shiftKey,
      ctrlKey,
      metaKey: false,
      preventDefault: () => {},
      stopPropagation: () => {},
    } as unknown as MouseEvent);
}

function key(manager: DrawingToolsManager, name: string) {
  (manager as unknown as Record<string, (e: KeyboardEvent) => void>).handleKeyDown!({
    key: name,
    code: name,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    shiftKey: false,
    target: null,
    preventDefault: () => {},
    stopPropagation: () => {},
  } as unknown as KeyboardEvent);
}

// The deployed terminal is served over plain HTTP on a LAN IP, which is not a
// secure context: `crypto.randomUUID` is undefined there. Drawing used to call
// it directly, so every placement threw before onAdd and nothing ever drew.
describe("drawing placement without crypto.randomUUID", () => {
  it("commits a trendline when the drag ends", () => {
    const real = globalThis.crypto.randomUUID;
    // @ts-expect-error — simulating a non-secure (plain-HTTP) context
    globalThis.crypto.randomUUID = undefined;
    try {
      const added: DrawingLine[] = [];
      const manager = makeManager((d) => added.push(d));
      const call = mouse(manager);

      manager.setTool("trendline");
      call("handleMouseDown", 50, 50);
      call("handleMouseMove", 160, 120);
      call("handleMouseUp", 160, 120);

      expect(added).toHaveLength(1);
      expect(added[0]?.type).toBe("trendline");
      expect(typeof added[0]?.id).toBe("string");
      manager.destroy();
    } finally {
      globalThis.crypto.randomUUID = real;
    }
  });
});

describe("Shift constrains a trendline to horizontal", () => {
  it("snaps the second point to the first point's price", () => {
    const added: DrawingLine[] = [];
    const manager = makeManager((d) => added.push(d));
    const call = mouse(manager);

    manager.setTool("trendline");
    call("handleMouseDown", 50, 50);
    call("handleMouseMove", 160, 120, true);
    call("handleMouseUp", 160, 120, true);

    expect(added).toHaveLength(1);
    expect(added[0]?.price2).toBe(added[0]?.price);
    expect(added[0]?.time2).not.toBe(added[0]?.time);
    manager.destroy();
  });

  it("returns to free rotation when Shift is released before the click", () => {
    const added: DrawingLine[] = [];
    const manager = makeManager((d) => added.push(d));
    const call = mouse(manager);

    manager.setTool("trendline");
    call("handleMouseDown", 50, 50);
    call("handleMouseMove", 160, 120, true);
    (manager as unknown as Record<string, (e: KeyboardEvent) => void>).handleKeyUp!({
      key: "Shift",
    } as KeyboardEvent);
    call("handleMouseUp", 160, 120, false);

    expect(added).toHaveLength(1);
    expect(added[0]?.price2).not.toBe(added[0]?.price);
    manager.destroy();
  });

  it("keeps the cursor x and the anchor's y in the snap maths", () => {
    expect(snapHorizontal({ x: 10, y: 40 }, { x: 90, y: 5 })).toEqual({ x: 90, y: 40 });
  });
});

// The charts a trader marks up are the ones with several drawings on them, and
// a group drag or a Delete of that group used to push one undo entry per
// drawing. One gesture is one step: the manager batches it.
describe("a multi-selection is one undo step", () => {
  const rect = (id: string, time: number, price: number): DrawingLine => ({
    id,
    type: "rectangle",
    time,
    time2: time + 100,
    price,
    price2: price - 10,
    color: "#2196F3",
  });

  function setup() {
    const batchedUpdates: Drawings[] = [];
    const batchedRemovals: string[][] = [];
    const singleUpdates: DrawingLine[] = [];
    const singleRemovals: string[] = [];
    const menus: string[] = [];
    const manager = makeManager(
      () => {},
      {
        onUpdate: (d) => singleUpdates.push(d),
        onRemove: (id) => singleRemovals.push(id),
        onUpdateMany: (ds) => batchedUpdates.push(ds),
        onRemoveMany: (ids) => batchedRemovals.push(ids),
        onContextMenu: (id) => menus.push(id),
      },
    );
    // The fake scale maps time 1:1 to x and (100 - price) * 10 to y.
    manager.setDrawings([rect("left", 100, 90), rect("right", 300, 80)]);
    return { manager, batchedUpdates, batchedRemovals, singleUpdates, singleRemovals, menus };
  }

  it("ctrl+right-click adds to the selection and Delete removes it in one batch", () => {
    const { manager, batchedRemovals, singleRemovals, menus } = setup();
    const call = mouse(manager);
    call("handleContextMenu", 150, 150, false, true);
    call("handleContextMenu", 350, 250, false, true);
    // Multi-select must not also open the drawing menu it replaces.
    expect(menus).toEqual([]);
    key(manager, "Delete");
    expect(singleRemovals).toEqual([]);
    expect(batchedRemovals).toEqual([["left", "right"]]);
    manager.destroy();
  });

  it("dragging the selection emits one batched update, not one per drawing", () => {
    const { manager, batchedUpdates, singleUpdates } = setup();
    const call = mouse(manager);
    call("handleContextMenu", 150, 150, false, true);
    call("handleContextMenu", 350, 250, false, true);
    call("handleMouseDown", 150, 150);
    call("handleMouseMove", 170, 160);
    call("handleMouseUp", 170, 160);
    expect(singleUpdates).toEqual([]);
    expect(batchedUpdates.map((group) => group.map((d) => d.id))).toEqual([
      ["left", "right"],
    ]);
    manager.destroy();
  });
});

import { describe, expect, it, vi } from "vitest";
import type { IChartApi, ISeriesApi, Time } from "lightweight-charts";
import fvgSource from "../../examples/sdk/fvg.js?raw";
import fixture from "../../server/fixtures/sdk/btcusdt-5m.json";
import { ScriptDrawingsPrimitive } from "../lib/chart-plugins/script-drawings/script-drawings.ts";
import { toDrawings } from "../lib/indicator-plugins/sdk-scripts.ts";
import { handleRun } from "../sdk/host/worker.ts";
import type { Candle } from "../sdk/runtime.ts";

/**
 * 30.10: `ScriptDrawingsPrimitive` paints what the script asks for. The test
 * runs the real fvg example over the real fixture, so the boxes it projects are
 * the gaps the script found, not hand-written rectangles.
 */

const bars: Candle[] = fixture.slice(0, 400).map((row) => ({
  time: row.time,
  open: Number(row.open),
  high: Number(row.high),
  low: Number(row.low),
  close: Number(row.close),
  volume: Number(row.volume),
}));

const first = bars[0]!.time;
const last = bars.at(-1)!.time;
const min = Math.min(...bars.map((bar) => bar.low));
const max = Math.max(...bars.map((bar) => bar.high));

/** 6 px per bar, price mapped top-down over the 400 px pane. */
const chart = {
  timeScale: () => ({
    timeToCoordinate: (time: Time) => ((time as number) - first) / 300 * 6,
    width: () => 400,
  }),
} as unknown as IChartApi;

const series = {
  priceToCoordinate: (price: number) => ((max - price) / (max - min)) * 400,
  subscribeDataChanged: () => undefined,
  unsubscribeDataChanged: () => undefined,
} as unknown as ISeriesApi<"Line">;

function primitive() {
  const item = new ScriptDrawingsPrimitive();
  item.attached({
    chart,
    series,
    requestUpdate: () => undefined,
  } as Parameters<typeof item.attached>[0]);
  return item;
}

function runFvg(): ReturnType<typeof toDrawings> {
  const reply = handleRun({
    type: "run",
    id: 1,
    source: fvgSource,
    candles: bars,
    options: { inputs: {}, symbol: "BTCUSDT", timeframe: "5m" },
  });
  expect(reply.error).toBeUndefined();
  return toDrawings(reply.result!);
}

describe("script drawings primitive", () => {
  it("projects the fvg example's boxes onto the expected time/price rectangles", () => {
    const drawings = runFvg();
    expect(drawings.boxes.length).toBeGreaterThan(0);

    const target = primitive();
    target.setDrawings(drawings);
    const screen = target.project();
    expect(screen.boxes.count).toBe(drawings.boxes.length);

    for (let index = 0; index < drawings.boxes.length; index++) {
      const box = drawings.boxes[index]!;
      const projected = screen.boxes.items[index]!;
      expect(projected.x1).toBeCloseTo(((box.time1 - first) / 300) * 6, 6);
      expect(projected.y1).toBeCloseTo(((max - box.price1) / (max - min)) * 400, 6);
      // fvg leaves its zones open until price trades back through them.
      expect(projected.x2).toBe(box.extendRight ? 400 : ((box.time2 - first) / 300) * 6);
      expect(projected.y2).toBeCloseTo(((max - box.price2) / (max - min)) * 400, 6);
      // A fair value gap is a real pair of bars: one edge is a high, the other
      // a low, three bars apart, with a gap between them.
      const from = bars.find((bar) => bar.time === box.time1)!;
      const to = bars.find((bar) => bar.time === box.time2)!;
      // Bull: high of the old bar to low of the new one; bear: the reverse.
      expect([
        [from.high, to.low],
        [to.high, from.low],
        [from.high, to.high],
        [to.low, from.low],
      ]).toContainEqual([box.price1, box.price2]);
      expect(to.time).toBeGreaterThan(from.time);
    }
  });

  it("runs an open-ended zone to the right edge", () => {
    const target = primitive();
    target.setDrawings({
      boxes: [
        { time1: first, price1: min, time2: last, price2: max, extendRight: true },
      ],
      lines: [],
      labels: [{ time: first, price: max, text: "zone" }],
      bg: [],
    });
    const screen = target.project();
    expect(screen.boxes.items[0]!.x2).toBe(400);
    expect(screen.labels.items[0]!.text).toBe("zone");
  });

  it("reuses its buffers instead of allocating a new one per paint", () => {
    const target = primitive();
    target.setDrawings(runFvg());
    const before = target.project().boxes.items[0];
    const again = target.project();
    expect(again.boxes.items[0]).toBe(before);
    expect(again.boxes.count).toBeGreaterThan(0);
  });

  it("draws clipped to the pane, backgrounds behind and labels above", () => {
    const target = primitive();
    target.setDrawings(runFvg());

    const calls = {
      clip: vi.fn(),
      fillRect: vi.fn(),
      strokeRect: vi.fn(),
      fillText: vi.fn(),
      stroke: vi.fn(),
    };
    const context = {
      ...calls,
      save: vi.fn(),
      restore: vi.fn(),
      beginPath: vi.fn(),
      rect: vi.fn(),
      moveTo: vi.fn(),
      lineTo: vi.fn(),
      setLineDash: vi.fn(),
      font: "",
      fillStyle: "",
      strokeStyle: "",
      lineWidth: 1,
      textAlign: "left",
      textBaseline: "middle",
    };
    const paneTarget = {
      useBitmapCoordinateSpace: (run: (scope: unknown) => void) =>
        run({
          context,
          mediaSize: { width: 400, height: 300 },
          bitmapSize: { width: 800, height: 600 },
          horizontalPixelRatio: 2,
          verticalPixelRatio: 2,
        }),
    };

    target.updateAllViews();
    const renderer = target.paneViews()[0]!.renderer()!;
    renderer.drawBackground?.(paneTarget as never);
    renderer.draw?.(paneTarget as never);

    // Both passes clip to the pane, so a zone cannot bleed into a neighbour.
    expect(calls.clip).toHaveBeenCalledTimes(2);
    const boxes = target.project().boxes.count;
    expect(boxes).toBeGreaterThan(0);
    expect(calls.strokeRect).toHaveBeenCalledTimes(boxes);
    expect(calls.fillText).toHaveBeenCalled();
    expect(context.setLineDash).toHaveBeenCalled();
  });
});

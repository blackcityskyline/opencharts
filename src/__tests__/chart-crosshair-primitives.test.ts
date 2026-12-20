import { describe, expect, it, vi } from "vitest";
import type { IChartApi, MouseEventParams, SeriesAttachedParameter, Time } from "lightweight-charts";

import { CrosshairHighlightPrimitive } from "@/lib/chart-plugins/highlight-bar-crosshair/highlight-bar-crosshair.ts";
import { TooltipPrimitive } from "@/lib/chart-plugins/tooltip/tooltip.ts";

type Handler = (param: MouseEventParams<Time>) => void;

function fakeChart(handlerSlot: { current?: Handler }) {
  const host = document.createElement("div");
  const parent = document.createElement("div");
  parent.style.position = "relative";
  parent.appendChild(host);
  document.body.appendChild(parent);
  const chart = {
    chartElement: () => host,
    applyOptions: vi.fn(),
    subscribeCrosshairMove: (handler: Handler) => {
      handlerSlot.current = handler;
    },
    unsubscribeCrosshairMove: vi.fn(),
    priceScale: () => ({ width: () => 0 }),
    timeScale: () => ({
      width: () => 400,
      logicalToCoordinate: (logical: number) => logical * 10,
      getVisibleLogicalRange: () => ({ from: 0, to: 10 }),
    }),
  } as unknown as IChartApi;
  return { chart, host, parent };
}

describe("crosshair primitives at logical index zero", () => {
  it("draws the tooltip primitive at index zero", () => {
    const slot: { current?: Handler } = {};
    const { chart, parent } = fakeChart(slot);
    const series = {} as never;
    const primitive = new TooltipPrimitive({});
    primitive.attached({ chart, series, requestUpdate: () => undefined } as unknown as SeriesAttachedParameter<Time>);
    const seriesData = new Map([[series, { time: 1 as Time, close: 1.2 }]]);
    slot.current!({
      logical: 0 as never,
      time: 1 as Time,
      point: { x: 0, y: 10 },
      seriesData,
    } as unknown as MouseEventParams<Time>);
    expect(primitive._data.visible).toBe(true);
    expect(primitive._data.x).toBe(0);
    primitive.detached();
    parent.remove();
  });

  it("draws the highlight primitive at index zero", () => {
    const slot: { current?: Handler } = {};
    const { chart, parent } = fakeChart(slot);
    const primitive = new CrosshairHighlightPrimitive({});
    primitive.attached({
      chart,
      series: {} as never,
      requestUpdate: () => undefined,
    } as unknown as SeriesAttachedParameter<Time>);
    slot.current!({ logical: 0 as never } as unknown as MouseEventParams<Time>);
    expect(primitive._data.visible).toBe(true);
    expect(primitive._data.x).toBe(0);
    primitive.detached();
    parent.remove();
  });
});

import { renderHook } from "@testing-library/react";
import type { CandlestickData, IChartApi, ISeriesApi, Time } from "lightweight-charts";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createInstance } from "../lib/indicator-plugins/instances.ts";
import type { IndicatorInstance } from "../lib/indicator-plugins/types.ts";
import { useIndicators } from "../pages/trading/useIndicators.ts";
import { toast } from "../services/toast.ts";

/**
 * The renderer is the one place every indicator passes through, so it is worth
 * a check of its own: plugins must reach the right pane, a removed plugin must
 * take its series and pane with it, and markers must land on the series that
 * owns them.
 */

/** Captured marker plugins, one per `createSeriesMarkers` call. */
const markerApis: Array<{ series: unknown; setMarkers: ReturnType<typeof vi.fn> }> = [];

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("lightweight-charts")>();
  return {
    ...actual,
    createSeriesMarkers: vi.fn((series: unknown) => {
      const api = { series, setMarkers: vi.fn() };
      markerApis.push(api);
      return api;
    }),
  };
});

function fakeChart({ height = 400 }: { height?: number } = {}) {
  const candles = { createPriceLine: vi.fn(), removePriceLine: vi.fn() };

  const panes: Array<{
    getHeight: () => number;
    setHeight: ReturnType<typeof vi.fn>;
    setStretchFactor: ReturnType<typeof vi.fn>;
    getSeries: () => unknown[];
    attachPrimitive: ReturnType<typeof vi.fn>;
    paneIndex: () => number;
    moveTo: (index: number) => void;
  }> = [];

  const makePane = (owner?: unknown) => {
    const pane = {
      getHeight: () => (panes[0] === pane ? height : 140),
      setHeight: vi.fn(),
      setStretchFactor: vi.fn(),
      getSeries: () => (owner ? [owner] : []),
      attachPrimitive: vi.fn(),
      paneIndex: () => panes.indexOf(pane),
      moveTo: (index: number) => {
        const from = panes.indexOf(pane);
        if (from < 0) return;
        panes.splice(from, 1);
        panes.splice(index, 0, pane);
      },
    };
    panes.push(pane);
    return pane;
  };
  makePane(candles);

  const created: Array<{
    definition: unknown;
    options: Record<string, unknown>;
    paneIndex: number;
    setData: ReturnType<typeof vi.fn>;
    createPriceLine: ReturnType<typeof vi.fn>;
    removePriceLine: ReturnType<typeof vi.fn>;
  }> = [];

  const chart = {
    addSeries: vi.fn((definition: unknown, options: unknown, paneIndex = 0) => {
      const api = {
        definition,
        options: (options ?? {}) as Record<string, unknown>,
        paneIndex,
        setData: vi.fn(),
        createPriceLine: vi.fn(),
        removePriceLine: vi.fn(),
      };
      created.push(api);
      return api;
    }),
    addPane: vi.fn(() => makePane()),
    removePane: vi.fn((index: number) => {
      panes.splice(index, 1);
    }),
    panes: vi.fn(() => panes),
    chartElement: vi.fn(() => ({ clientHeight: height })),
    removeSeries: vi.fn(),
  };
  return { chart, candles, panes, created };
}

/** A walk long enough for every default period, with visible swing structure. */
const walk: CandlestickData<Time>[] = Array.from({ length: 200 }, (_, i) => {
  const high = 100 + Math.sin(i / 3) * 5 + (i % 7) / 10;
  return {
    time: (1_700_000_000 + i * 60) as Time,
    open: high - 1,
    high,
    low: high - 2,
    close: high - 1,
  };
});

function mount(instances: IndicatorInstance[]) {
  const fake = fakeChart();
  const chartRef = { current: fake.chart as unknown as IChartApi };
  const candleRef = { current: fake.candles as unknown as ISeriesApi<"Candlestick"> };
  const hook = renderHook(
    ({ active }: { active: IndicatorInstance[] }) =>
      useIndicators(chartRef, candleRef, walk, active, true, 0, "15m"),
    { initialProps: { active: instances } },
  );
  return { ...fake, ...hook };
}

beforeEach(() => {
  markerApis.length = 0;
});

describe("indicator renderer", () => {
  it("draws an overlay on the price pane without adding a pane", () => {
    const { chart, created } = mount([createInstance("TT_EMA")!]);
    expect(chart.addPane).not.toHaveBeenCalled();
    expect(created).toHaveLength(1);
    expect(created[0]!.paneIndex).toBe(0);
    expect(created[0]!.setData).toHaveBeenCalled();
  });

  it("does not title a series, so no name plate is painted over the pane", () => {
    const { created } = mount([createInstance("TT_310")!]);
    expect(created.length).toBeGreaterThan(0);
    for (const series of created) {
      expect(series.options.title).toBeUndefined();
    }
  });

  it("puts a `below` indicator in its own sized pane", () => {
    const { chart, created } = mount([createInstance("TT_310")!]);
    expect(chart.addPane).toHaveBeenCalledTimes(1);
    expect(created.length).toBeGreaterThan(0);
    expect(created.every((s) => s.paneIndex === 1)).toBe(true);
    // Heights are ratios, not pixels: the price pane takes the remainder.
    expect(chart.panes()[1]!.setStretchFactor).toHaveBeenCalledWith(140);
    expect(chart.panes()[0]!.setStretchFactor).toHaveBeenCalledWith(232);
  });

  it("lifts an `above` indicator over the price pane", () => {
    const instance = createInstance("TT_310")!;
    const { chart, panes } = mount([{ ...instance, pane: "above" }]);
    expect(chart.addPane).toHaveBeenCalledTimes(1);
    // The oscillator is pane 0 now and the candles follow it.
    expect(panes[0]!.getSeries()).toEqual([]);
    expect(panes[1]!.getSeries()).toHaveLength(1);
    expect(panes[0]!.setStretchFactor).toHaveBeenCalledWith(140);
    expect(panes[1]!.setStretchFactor).toHaveBeenCalledWith(232);
  });

  it("reports one legend anchor per pane", () => {
    const { result } = mount([createInstance("RSI")!]);
    const anchors = result.current;
    expect(anchors).toHaveLength(2);
    expect(anchors[0]!.placement).toBe("overlay");
    expect(anchors[1]!.placement).toBe("below");
  });

  it("shrinks below panes on a short chart instead of the candles", () => {
    const fake = fakeChart({ height: 300 });
    const chartRef = { current: fake.chart as unknown as IChartApi };
    const candleRef = { current: fake.candles as unknown as ISeriesApi<"Candlestick"> };
    const placed = [createInstance("TT_310")!, createInstance("TT_RSI_DIV")!];
    renderHook(() => useIndicators(chartRef, candleRef, walk, placed, true, 0, "15m"));
    const heights = fake.chart.panes().slice(1).map((p) =>
      Math.round(p.setStretchFactor.mock.calls[0]![0] as number),
    );
    expect(heights).toEqual([83, 83]);
    // 300 - 28 axis - 165 budget, so the candles keep more than a third.
    expect(fake.chart.panes()[0]!.setStretchFactor).toHaveBeenCalledWith(107);
  });

  it("gives each `below` instance its own pane", () => {
    const { chart, created } = mount([
      createInstance("TT_310")!,
      createInstance("TT_RSI_DIV")!,
    ]);
    expect(chart.addPane).toHaveBeenCalledTimes(2);
    const panes = new Set(created.map((s) => s.paneIndex));
    expect(panes).toEqual(new Set([1, 2]));
  });

  it("hands overlay markers to the candle series", () => {
    const { candles } = mount([createInstance("TT_FRACTALS")!]);
    const api = markerApis.find((a) => a.series === candles);
    expect(api).toBeDefined();
    const markers = api!.setMarkers.mock.calls.at(-1)?.[0] as Array<{
      time: number;
      position: string;
      shape: string;
    }>;
    expect(markers.length).toBeGreaterThan(0);
    for (const marker of markers) {
      expect(Number.isFinite(marker.time)).toBe(true);
      expect(["aboveBar", "belowBar"]).toContain(marker.position);
      expect(["arrowDown", "arrowUp"]).toContain(marker.shape);
    }
  });

  it("keeps a pane indicator's markers inside its own pane", () => {
    const instance = createInstance("TT_RSI_DIV")!;
    const { created, candles } = mount([
      { ...instance, params: { ...instance.params, period: 5 } },
    ]);
    expect(created[0]!.paneIndex).toBe(1);
    const paneApi = markerApis.find((api) => api.series === created[0]);
    expect(paneApi).toBeDefined();
    const markers = paneApi!.setMarkers.mock.calls.at(-1)?.[0] as Array<{ time: number }>;
    expect(markers.length).toBeGreaterThan(0);
    const candleApi = markerApis.find((api) => api.series === candles);
    for (const call of candleApi?.setMarkers.mock.calls ?? []) {
      expect(call[0]).toEqual([]);
    }
  });

  it("removes the series and the pane when an indicator is toggled off", () => {
    const { chart, rerender } = mount([createInstance("TT_310")!]);
    const seriesCount = chart.addSeries.mock.calls.length;
    expect(seriesCount).toBeGreaterThan(0);

    rerender({ active: [] });
    expect(chart.removeSeries).toHaveBeenCalledTimes(seriesCount);
    expect(chart.removePane).toHaveBeenCalledWith(1);
  });

  it("paints a series from the instance's style overrides", () => {
    const instance = createInstance("TT_310")!;
    const { created } = mount([
      { ...instance, style: { "series:line:color": "#112233", "series:line:width": 3 } },
    ]);
    const line = created.find((series) => series.options.color === "#112233");
    expect(line).toBeDefined();
    expect(line!.options.lineWidth).toBe(3);
  });

  it("repaints indicator markers when the chart is recreated", () => {
    const first = fakeChart();
    const second = fakeChart();
    const chartRef = { current: first.chart as unknown as IChartApi };
    const candleRef = { current: first.candles as unknown as ISeriesApi<"Candlestick"> };
    const active = [createInstance("TT_FRACTALS")!];
    const volumes: never[] = [];
    const { rerender } = renderHook(
      ({ epoch }: { epoch: number }) =>
        useIndicators(chartRef, candleRef, walk, active, true, epoch, "15m", volumes),
      { initialProps: { epoch: 0 } },
    );
    const before = markerApis.length;

    chartRef.current = second.chart as unknown as IChartApi;
    candleRef.current = second.candles as unknown as ISeriesApi<"Candlestick">;
    rerender({ epoch: 1 });

    const fresh = markerApis.slice(before).find((api) => api.series === second.candles);
    expect(fresh).toBeDefined();
    const markers = fresh!.setMarkers.mock.calls.at(-1)?.[0] as unknown[] | undefined;
    expect(markers?.length ?? 0).toBeGreaterThan(0);
  });

  it("ignores an id that no plugin claims, instead of throwing", () => {
    const { chart, created } = mount([{ uid: "x", type: "NOPE", params: {} }]);
    expect(created).toHaveLength(0);
    expect(chart.addPane).not.toHaveBeenCalled();
  });
  it("keys alerts per instance so two indicators may share an alert id", () => {
    const toasts: string[] = [];
    const stop = toast.subscribe((entry) => toasts.push(entry.title));
    const alert = {
      id: "shared",
      condition: "greater" as const,
      value: -1e9,
      interval: "",
      expiration: null,
      message: "",
    };
    const first = createInstance("TT_EMA")!;
    const second = createInstance("TT_EMA")!;
    mount([
      { ...first, uid: "a", alerts: [alert] },
      { ...second, uid: "b", alerts: [alert] },
    ]);
    stop();
    expect(toasts).toHaveLength(2);
  });

  it("forgets fired alerts when their indicator is removed", () => {
    const toasts: string[] = [];
    const stop = toast.subscribe((entry) => toasts.push(entry.title));
    const instance: IndicatorInstance = {
      ...createInstance("TT_EMA")!,
      uid: "a",
      alerts: [
        {
          id: "al",
          condition: "greater",
          value: -1e9,
          interval: "",
          expiration: null,
          message: "",
        },
      ],
    };
    const { rerender } = mount([instance]);
    rerender({ active: [] });
    rerender({ active: [instance] });
    stop();
    expect(toasts).toHaveLength(2);
  });
});

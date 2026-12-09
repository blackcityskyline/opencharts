import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DrawingLine } from "@/pages/trading/constants";
import type { IndicatorInstance } from "@/lib/indicator-plugins/types";

/**
 * 42.8 — the offscreen capture. The chart library and the indicator hook are
 * stubbed (jsdom has no canvas and no WebGL); everything the capture owns is
 * real: the position drawing, the ratio label, the footer stamp, the sizing and
 * the container cleanup.
 */

const attached: Array<{ kind: string; drawings: DrawingLine[] }> = [];
let markers: unknown[] = [];
let drawnSize: { width: number; height: number } | null = null;

const series = {
  setData: vi.fn(),
  attachPrimitive: vi.fn((primitive: { attached?: (arg: unknown) => void }) => {
    primitive.attached?.({ chart, series, requestUpdate: () => {} });
  }),
  detachPrimitive: vi.fn(),
  subscribeDataChanged: vi.fn(),
  unsubscribeDataChanged: vi.fn(),
  priceFormatter: () => ({ format: (value: number) => value.toFixed(5) }),
  priceToCoordinate: () => 100,
  createPriceLine: vi.fn(),
};

const chart = {
  addSeries: vi.fn(() => series),
  timeScale: () => ({ fitContent: vi.fn() }),
  chartElement: () => document.createElement("div"),
  panes: () => [],
  remove: vi.fn(),
  takeScreenshot: () => ({ width: 1600, height: 900 }),
};

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("lightweight-charts")>();
  return {
    ...actual,
    createChart: vi.fn(() => chart),
    createSeriesMarkers: vi.fn((_series: unknown, list: unknown[]) => {
      markers = list;
      return { setMarkers: vi.fn() };
    }),
  };
});

vi.mock("../pages/trading/useIndicators.ts", () => ({
  useIndicators: vi.fn(),
}));

import { useIndicators } from "../pages/trading/useIndicators.ts";
import {
  footerStamp,
  positionDrawing,
  renderTradeImage,
  stampOffset,
  stampTime,
  type TradeCaptureInput,
} from "../lib/trade-capture.ts";
import {
  positionRatio,
  positionReadout,
} from "../lib/chart-plugins/drawing-tools/renderers.ts";

const info = {
  accountEquity: 0,
  priceFormat: (value: number) => value.toFixed(5),
};

function candle(time: number, price: number) {
  return { time, open: price, high: price + 0.001, low: price - 0.001, close: price };
}

const candles = Array.from({ length: 40 }, (_, index) => candle(1_700_000_000 + index * 300, 1.1 + index * 0.0001));

function input(overrides: Partial<TradeCaptureInput> = {}): TradeCaptureInput {
  return {
    symbol: "EURUSD",
    tf: "M5",
    candles,
    viewState: {
      drawings: [
        { id: "trend-1", type: "trendline", price: 1.1, price2: 1.105, time: 1_700_000_000, time2: 1_700_003_600, color: "#fff" },
        { id: "rect-1", type: "rectangle", price: 1.102, price2: 1.099, time: 1_700_000_000, time2: 1_700_003_600, color: "#2196f3" },
      ],
      indicators: [
        { uid: "sma-1", type: "SMA", params: { length: 20 } },
        { uid: "sdk-1", type: "SDK_SCRIPT", params: {} },
      ] as IndicatorInstance[],
      chartType: "candlestick",
      theme: "dark",
      timezone: "utc",
    },
    levels: { entry: 1.1, stop: 1.098, take: 1.1048, exit: 1.1048 },
    size: { width: 800, height: 450 },
    timezone: "utc",
    at: 1_700_000_000 + 20 * 300,
    lots: 0.5,
    riskMoney: 200,
    rewardMoney: 480,
    closed: true,
    ...overrides,
  };
}

beforeEach(() => {
  attached.length = 0;
  markers = [];
  drawnSize = null;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage: (_shot: unknown, _x: number, _y: number, width: number, height: number) => {
      drawnSize = { width, height };
    },
    fillRect: vi.fn(),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    stroke: vi.fn(),
    fillText: vi.fn(),
    set fillStyle(_value: string) {},
    set strokeStyle(_value: string) {},
    set lineWidth(_value: number) {},
    set font(_value: string) {},
    set textBaseline(_value: string) {},
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => {
    callback(new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], { type: "image/png" }));
  });
  vi.mocked(useIndicators).mockClear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("the position tool carries the trade", () => {
  it("puts the zones on the trade's own prices and labels the ratio", () => {
    const long = positionDrawing(
      { entry: 1.1, stop: 1.098, take: 1.1048, exit: 1.1048 },
      { side: "long", from: 1_000, to: 2_000, lots: 0.5, riskMoney: 200, rewardMoney: 480 },
    );
    expect(long.type).toBe("position");
    expect(long.side).toBe("long");
    expect(long.price).toBe(1.1);
    expect(long.stopPrice).toBe(1.098);
    expect(long.targetPrice).toBe(1.1048);
    expect(long.lots).toBe(0.5);
    expect(long.exitPrice).toBe(1.1048);
    expect(positionRatio(long)).toBeCloseTo((1.1048 - 1.1) / (1.1 - 1.098), 12);
    expect(positionRatio(long)).toBeCloseTo(2.4, 12);
    const lines = positionReadout(long, info);
    expect(lines[0]).toBe("Long  2.4R");
    expect(lines.join("\n")).toContain("0.5 lots");
    expect(lines.join("\n")).toContain("Risk $200");

    const short = positionDrawing(
      { entry: 1.1, stop: 1.102, take: 1.0952 },
      { side: "short", from: 1_000, to: 2_000 },
    );
    expect(positionRatio(short)).toBeCloseTo((1.0952 - 1.1) / (1.1 - 1.102), 12);
    expect(positionRatio(short)).toBeCloseTo(2.4, 12);
    expect(positionReadout(short, info)[0]).toBe("Short  2.4R");

    const noTake = positionDrawing({ entry: 1.1, stop: 1.098 }, { side: "long", from: 1_000, to: 2_000 });
    expect(positionRatio(noTake)).toBeNull();
    expect(positionReadout(noTake, info)[0]).toBe("Long");
    expect(positionReadout(noTake, info).join("")).not.toContain("R");
  });
});

describe("the stamp is built from the arguments", () => {
  it("formats the time and offset in the requested zone", () => {
    const at = 1_700_000_000; // 2023-11-14T22:13:20Z
    expect(stampTime(at, "utc")).toBe("2023-11-14 22:13:20");
    expect(stampTime(at, "America/New_York")).toBe("2023-11-14 17:13:20");
    expect(stampOffset(at, "America/New_York")).toBe("UTC-05:00");
    expect(
      footerStamp({ symbol: "EURUSD", tf: "M5", at, timezone: "utc" }),
    ).toBe("EURUSD M5  2023-11-14 22:13:20  UTC+00:00");
  });
});

describe("renderTradeImage", () => {
  it("paints the frozen objects on M5 and on H1 and removes its container", async () => {
    const m5 = await renderTradeImage(input());
    expect(m5.type).toBe("image/png");
    // 1 trend line + 1 rectangle from the view state + the trade position.
    expect(series.attachPrimitive).toHaveBeenCalledTimes(1);
    const primitive = vi.mocked(series.attachPrimitive).mock.calls[0]![0] as unknown as {
      resolveEntries: () => unknown[];
    };
    expect(typeof primitive.resolveEntries).toBe("function");
    // The real drawing primitive was given all three drawings.
    expect(
      (primitive as unknown as { _drawings: DrawingLine[] })._drawings.map((d) => d.id),
    ).toEqual(["trend-1", "rect-1", "trade-position"]);
    // The real indicator hook got the frozen instances and the timeframe.
    const call = vi.mocked(useIndicators).mock.calls.at(-1)!;
    expect(call[3].map((instance) => instance.type)).toEqual(["SMA", "SDK_SCRIPT"]);
    expect(call[6]).toBe("M5");
    // The exit marker is on the last visible bar.
    expect(markers).toHaveLength(1);
    expect((markers[0] as { text: string }).text).toBe("Exit");
    // The canvas is the requested size at devicePixelRatio 2.
    expect(drawnSize).toEqual({ width: 1600, height: 900 });
    expect(document.querySelector('[data-trade-capture="1"]')).toBeNull();
    expect(chart.remove).toHaveBeenCalled();

    await renderTradeImage(input({ tf: "H1" }));
    expect(vi.mocked(useIndicators).mock.calls.at(-1)![6]).toBe("H1");
    expect(document.querySelector('[data-trade-capture="1"]')).toBeNull();
  });

  it("removes the container when the capture fails", async () => {
    await expect(
      renderTradeImage(input({ candles: [] })),
    ).rejects.toThrow("no candles before the trade time");
    expect(document.querySelector('[data-trade-capture="1"]')).toBeNull();
    expect(chart.remove).toHaveBeenCalled();
  });

  it("has no ratio and no marker for an open trade without a take", async () => {
    await renderTradeImage(
      input({ levels: { entry: 1.1, stop: 1.098 }, closed: false, tf: "M5" }),
    );
    const primitive = vi.mocked(series.attachPrimitive).mock.calls[0]![0] as unknown as {
      _drawings: DrawingLine[];
    };
    const position = primitive._drawings.at(-1)!;
    expect(position.targetPrice).toBeUndefined();
    expect(markers).toHaveLength(0);
  });
});

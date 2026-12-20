import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IChartApi, ISeriesApi, SeriesType, Time } from "lightweight-charts";

import { MagicEntryOverlay } from "@/lib/chart-plugins/magic-entry/overlay";
import { resolveEntry, type ResolveCtx } from "@/lib/chart-plugins/drawing-tools/resolve";
import {
  armTrade,
  getTradeState,
  resetTradeSession,
  setTradeConfig,
} from "@/lib/trade-session";
import type { OrderIntent, TradeToolState } from "@/lib/trade-tool";
import type { InstrumentSpec } from "@/lib/sizing";

/**
 * The magic entry on a stubbed chart: `coordinateToPrice` maps pixels to a
 * price, everything else is a fake. The reducer, the snapping and the intent
 * are the real ones.
 */

const SPEC: InstrumentSpec = {
  tickSize: 0.0001,
  tickValue: 10,
  lotStep: 0.01,
  minLot: 0.01,
  maxLot: 100,
};

let container: HTMLDivElement;
let overlay: MagicEntryOverlay;
let attach: ReturnType<typeof vi.fn>;
let detach: ReturnType<typeof vi.fn>;

function priceToY(price: number): number {
  return (1.2 - price) * 10_000;
}

function setup() {
  attach = vi.fn();
  detach = vi.fn();
  const series = {
    coordinateToPrice: (y: number) => 1.2 - y / 10_000,
    attachPrimitive: attach,
    detachPrimitive: detach,
  } as unknown as ISeriesApi<SeriesType>;
  container = document.createElement("div");
  container.getBoundingClientRect = () =>
    ({ top: 0, left: 0, right: 400, bottom: 400, width: 400, height: 400, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect;
  document.body.append(container);
  setTradeConfig({
    lastPrice: 1.2,
    spec: SPEC,
    balance: 10_000,
    equity: 10_000,
    accountCurrency: "USD",
  });
  return series;
}

function createSeries(options: { onIntent?: (intent: OrderIntent) => void; onState?: (state: TradeToolState) => void }) {
  const series = setup();
  overlay = new MagicEntryOverlay({
    chart: {} as IChartApi,
    series,
    container,
    ...options,
  });
  return series;
}

function at(price: number) {
  container.dispatchEvent(
    new MouseEvent("pointermove", { clientY: priceToY(price), bubbles: true }) as unknown as PointerEvent,
  );
}

function click(price: number) {
  container.dispatchEvent(
    new MouseEvent("pointerdown", { clientY: priceToY(price), bubbles: true, cancelable: true }) as unknown as PointerEvent,
  );
}

beforeEach(() => {
  resetTradeSession();
  setTradeConfig(null);
  localStorage.clear();
});

afterEach(() => {
  overlay?.destroy();
  container?.remove();
  resetTradeSession();
  setTradeConfig(null);
  vi.restoreAllMocks();
});

describe("magic entry overlay", () => {
  it("turns a market flow into one intent and clears the lines", () => {
    const intents: OrderIntent[] = [];
    createSeries({ onIntent: (intent) => intents.push(intent) });

    armTrade("market");
    expect(overlay.shown()).toHaveLength(0);
    at(1.19);
    expect(overlay.shown()[0]).toMatchObject({ type: "position", side: "long" });
    click(1.19);
    click(1.23);

    expect(intents).toHaveLength(1);
    expect(intents[0]).toMatchObject({ side: "long", type: "market", stop: 1.19, take: 1.23 });
    expect(intents[0]?.lots).toBeGreaterThan(0);
    expect(overlay.shown()).toHaveLength(0);
    expect(detach).toHaveBeenCalled();
  });

  it("resolves the staged position to visible x coordinates on the chart", () => {
    createSeries({});
    armTrade("market");
    at(1.19);
    const drawing = overlay.shown()[0]!;
    expect(drawing.time).toBeUndefined();
    expect(drawing.time2).toBeUndefined();

    const data = Array.from({ length: 20 }, (_, index) => ({ time: (1_000 + index * 60) as Time }));
    const chart = {
      timeScale: () => ({
        timeToCoordinate: (time: number) => ((time - 1_000) / 60) * 10,
        logicalToCoordinate: (logical: number) => logical * 10,
      }),
    } as unknown as IChartApi;
    const series = {
      priceToCoordinate: (price: number) => priceToY(price),
      priceFormatter: () => ({ format: (price: number) => price.toFixed(5) }),
    } as unknown as ISeriesApi<SeriesType>;
    const ctx: ResolveCtx = { chart, series, intervalSec: 60, data };
    const resolved = resolveEntry(drawing, ctx, "normal");
    expect(resolved.x1).not.toBeNull();
    expect(resolved.x2).not.toBeNull();
    expect(resolved.x2!).toBeGreaterThan(resolved.x1!);
  });

  it("takes the three prices of a limit flow", () => {
    const intents: OrderIntent[] = [];
    createSeries({ onIntent: (intent) => intents.push(intent) });

    armTrade("limit");
    click(1.15);
    click(1.14);
    click(1.1);

    expect(intents).toHaveLength(1);
    expect(intents[0]).toMatchObject({
      side: "long",
      type: "limit",
      entry: 1.15,
      stop: 1.14,
      take: 1.1,
    });
  });

  it("refuses a stop on the wrong side of a limit entry with a message", () => {
    const errors: Array<string | null> = [];
    createSeries({ onState: (state) => errors.push(state.error) });

    armTrade("limit");
    click(1.15);
    click(1.16);
    expect(errors.at(-1)).toBe("wrong_side");
    expect(getTradeState().phase).not.toBe("ready");
  });

  it("removes the lines on Escape from any phase", () => {
    createSeries({});
    armTrade("market");
    at(1.19);
    click(1.19);
    expect(overlay.shown().length).toBe(1);

    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(overlay.shown()).toHaveLength(0);
    expect(getTradeState().phase).toBe("idle");
    expect(detach).toHaveBeenCalled();
  });
});

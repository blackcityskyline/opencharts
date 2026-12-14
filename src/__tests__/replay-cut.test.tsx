import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Candle } from "../services/schemas.ts";
import { useTradingStore } from "../services/store.tsx";
import { api } from "../services/api.ts";
import { ChartPanel } from "../pages/trading/ChartPanel.tsx";
import { replayDateForBar } from "../pages/trading/replay-start.ts";
import { toggleReplayArming } from "../pages/trading/replay-actions.ts";

/**
 * 34.1 — the replay cut. The chart is real; only `lightweight-charts` is
 * replaced, because it needs a canvas jsdom does not have. The click and
 * crosshair handlers are captured so the test drives the same delegates the
 * library fires for a mouse click and for a touch tap (both go through
 * `subscribeClick`; a tap is `_internal_tapEvent` → `_fireClickedDelegate`).
 */

const chartApi = vi.hoisted(() => ({
  click: null as null | ((param: { time?: unknown; seriesData?: Map<unknown, unknown> }) => void),
  crosshair: null as null | ((param: { time?: unknown; seriesData?: Map<unknown, unknown> }) => void),
}));

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const scale = () => ({ applyOptions: vi.fn(), width: () => 0, options: () => ({}) });
  const pane = () => ({
    setHeight: vi.fn(),
    setStretchFactor: vi.fn(),
    getHeight: () => 300,
    getHTMLElement: () => document.createElement("div"),
    getSeries: () => [],
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
    paneIndex: () => 0,
    moveTo: vi.fn(),
  });
  const createChart = () => {
    const target = {
      addSeries: vi.fn(() => ({
        setData: vi.fn(),
        update: vi.fn(),
        applyOptions: vi.fn(),
        priceScale: scale,
        createPriceLine: vi.fn(() => ({})),
        removePriceLine: vi.fn(),
        attachPrimitive: vi.fn(),
        detachPrimitive: vi.fn(),
        options: () => ({}),
      })),
      addPane: vi.fn(pane),
      removePane: vi.fn(),
      applyOptions: vi.fn(),
      options: () => ({}),
      panes: () => [pane()],
      priceScale: scale,
      chartElement: () => document.createElement("div"),
      remove: vi.fn(),
      resize: vi.fn(),
      subscribeClick: vi.fn((handler: (param: { time?: unknown }) => void) => {
        chartApi.click = handler;
      }),
      unsubscribeClick: vi.fn(),
      subscribeCrosshairMove: vi.fn((handler: (param: { time?: unknown }) => void) => {
        chartApi.crosshair = handler;
      }),
      unsubscribeCrosshairMove: vi.fn(),
      subscribeDblClick: vi.fn(),
      unsubscribeDblClick: vi.fn(),
      timeScale: () => ({
        applyOptions: vi.fn(),
        width: () => 800,
        fitContent: vi.fn(),
        scrollToRealTime: vi.fn(),
        scrollToPosition: vi.fn(),
        setVisibleLogicalRange: vi.fn(),
        getVisibleLogicalRange: () => null,
        subscribeVisibleLogicalRangeChange: vi.fn(),
        subscribeVisibleTimeRangeChange: vi.fn(),
        unsubscribeVisibleTimeRangeChange: vi.fn(),
        getVisibleRange: () => null,
        setVisibleRange: vi.fn(),
        unsubscribeVisibleLogicalRangeChange: vi.fn(),
        // The cut snaps to the centre of the bar under the pointer: left edge
        // 100 px, 6 px per bar → the line sits at 103 px.
        timeToCoordinate: () => 100,
        options: () => ({ barSpacing: 6 }),
        logicalToCoordinate: () => null,
        coordinateToLogical: () => null,
      }),
    };
    return new Proxy(target, {
      get: (object, property) =>
        property in object ? object[property as keyof typeof object] : vi.fn(),
    });
  };
  return {
    ...actual,
    createChart: vi.fn(createChart),
    createSeriesMarkers: vi.fn(() => ({ setMarkers: vi.fn(), applyOptions: vi.fn() })),
    createTextWatermark: vi.fn(() => ({ applyOptions: vi.fn(), detach: vi.fn() })),
  };
});

const BAR = 1_700_000_000;

const candles: Candle[] = [
  { time: BAR - 300, open: 90, high: 95, low: 88, close: 92, volume: 10 },
  { time: BAR, open: 92, high: 110, low: 85, close: 100, volume: 20 },
];

function harness() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ChartPanel
        candles={candles}
        selectedSymbol="EURUSD"
        timeframe="5m"
        isDark
        activeIndicators={[]}
        drawingTool="none"
        drawings={[]}
        onAddDrawing={() => {}}
        positions={[]}
        orders={[]}
        pipDigits={5}
      />
    </QueryClientProvider>,
  );
}

function surface(): HTMLElement {
  const element = document.querySelector<HTMLElement>("[data-chart-surface]");
  if (!element) throw new Error("chart surface missing");
  return element;
}

beforeEach(() => {
  chartApi.click = null;
  chartApi.crosshair = null;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    },
  );
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }));
  useTradingStore.setState({
    activeAccountId: "acc-1",
    selectedSymbol: "EURUSD",
    replayArming: true,
    isReplaying: false,
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  useTradingStore.setState({ replayArming: false, isReplaying: false, activeAccountId: null });
});

describe("the replay cut", () => {
  it("shows a scissors cursor, a bar-centre line and dimming to its right", async () => {
    harness();
    await waitFor(() => expect(chartApi.crosshair).not.toBeNull());

    // Armed: the cursor is the scissors glyph, not the crosshair.
    expect(surface().style.cursor).toMatch(/^url\("data:image\/svg\+xml/);

    act(() => chartApi.crosshair!({ time: BAR, seriesData: new Map() }));

    const line = document.querySelector<HTMLElement>("[data-replay-start-line]");
    const dim = document.querySelector<HTMLElement>("[data-replay-dim]");
    expect(line).not.toBeNull();
    expect(dim).not.toBeNull();
    expect(line!.style.left).toBe("103px");
    expect(dim!.style.left).toBe("103px");
    // Dimming starts at the line and covers the rest of the chart.
    expect(dim!.className).toContain("right-0");
  });

  it("starts replay at the clicked bar and clears the cut", async () => {
    const start = vi.spyOn(api, "replayStart").mockResolvedValue({ speed: 1, seed: null });
    const seek = vi.spyOn(api, "replaySeek").mockResolvedValue({
      cursorTimestamp: new Date(BAR * 1000).toISOString(),
    });
    harness();
    await waitFor(() => expect(chartApi.click).not.toBeNull());

    act(() => chartApi.click!({ time: BAR }));

    await waitFor(() => expect(seek).toHaveBeenCalledTimes(1));
    expect(start).toHaveBeenCalledWith("acc-1", replayDateForBar(BAR), expect.any(Number), "EURUSD");
    expect(seek).toHaveBeenCalledWith("acc-1", replayDateForBar(BAR), new Date(BAR * 1000).toISOString());
    // The cut is a one-shot mode.
    await waitFor(() => expect(useTradingStore.getState().replayArming).toBe(false));
  });

  it("Escape disarms and removes the line, the dimming and the glyph", async () => {
    harness();
    await waitFor(() => expect(chartApi.crosshair).not.toBeNull());
    act(() => chartApi.crosshair!({ time: BAR, seriesData: new Map() }));
    expect(document.querySelector("[data-replay-start-line]")).not.toBeNull();

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });

    expect(useTradingStore.getState().replayArming).toBe(false);
    expect(document.querySelector("[data-replay-start-line]")).toBeNull();
    expect(document.querySelector("[data-replay-dim]")).toBeNull();
    expect(surface().style.cursor).toBe("");
  });

  it("the replay glyph's toggle arms once and the second call disarms", () => {
    useTradingStore.setState({ replayArming: false, isReplaying: false });
    expect(toggleReplayArming()).toBe(true);
    expect(useTradingStore.getState().replayArming).toBe(true);
    expect(toggleReplayArming()).toBe(false);
    expect(useTradingStore.getState().replayArming).toBe(false);
  });

  it("does not arm while replay is already running", () => {
    useTradingStore.setState({ replayArming: false, isReplaying: true });
    expect(toggleReplayArming()).toBe(false);
    expect(useTradingStore.getState().replayArming).toBe(false);
  });
});

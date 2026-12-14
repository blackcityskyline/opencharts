import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Candle } from "../services/schemas.ts";
import type { Timeframe } from "../pages/trading/constants.ts";
import { createDemoAdapter } from "../adapter/demo.ts";
import { setAdapter } from "../adapter/registry.ts";
import { ChartPanel } from "../pages/trading/ChartPanel.tsx";
import { useCandles } from "../services/queries.ts";

/**
 * Symptom 4 of docs/diagnostics/2026-12-07-ui.md: for up to 3.5 s after a
 * timeframe switch the chart painted the previous timeframe's last bar (and a
 * tick could seed a bar from that bar's close). These are the real chart
 * component and the real `useCandles`; only `lightweight-charts` is replaced,
 * because it needs a canvas jsdom does not have.
 */

const chart = vi.hoisted(() => ({
  /** Every series the chart created, with the calls it recorded. */
  series: [] as Array<{
    setData: ReturnType<typeof vi.fn>;
    update: ReturnType<typeof vi.fn>;
  }>,
}));

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const scale = () => ({ applyOptions: vi.fn(), width: () => 0, options: () => ({}) });
  const series = () => {
    const created = { setData: vi.fn(), update: vi.fn() };
    chart.series.push(created);
    return {
      ...created,
      applyOptions: vi.fn(),
      priceScale: scale,
      createPriceLine: vi.fn(() => ({})),
      removePriceLine: vi.fn(),
      attachPrimitive: vi.fn(),
      detachPrimitive: vi.fn(),
      setMarkers: vi.fn(),
      options: () => ({}),
    };
  };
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
      addSeries: vi.fn(series),
      addPane: vi.fn(pane),
      removePane: vi.fn(),
      applyOptions: vi.fn(),
      options: () => ({}),
      panes: () => [pane()],
      priceScale: scale,
      chartElement: () => document.createElement("div"),
      remove: vi.fn(),
      resize: vi.fn(),
      subscribeClick: vi.fn(),
      unsubscribeClick: vi.fn(),
      subscribeCrosshairMove: vi.fn(),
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
        timeToCoordinate: () => null,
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

const SYMBOL = "EURUSD";

const fiveMinuteCandles: Candle[] = [
  { time: 1_700_000_000, open: 90, high: 95, low: 88, close: 92, volume: 10 },
  { time: 1_700_000_300, open: 92, high: 110, low: 85, close: 100, volume: 20 },
];

const hourCandles: Candle[] = [
  { time: 1_700_000_000, open: 200, high: 250, low: 180, close: 240, volume: 42 },
];

/** One resolve handle per requested timeframe. */
const pending = new Map<string, (candles: Candle[]) => void>();

function installAdapter(reads?: string[]) {
  const demo = createDemoAdapter();
  setAdapter({
    ...demo,
    ...(reads
      ? {
          storage: {
            get: async (key: string) => {
              reads.push(key);
              return null;
            },
            set: async () => {},
            remove: async () => {},
          },
        }
      : {}),
    marketData: {
      ...demo.marketData,
      supportedIntervals: ["1m", "5m", "1h"],
      getCandles: (request) =>
        new Promise<Candle[]>((resolve) => {
          pending.set(request.timeframe, resolve);
        }),
    },
  });
}

beforeEach(() => {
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
  chart.series.length = 0;
  pending.clear();
  installAdapter();
});

afterEach(() => {
  vi.unstubAllEnvs();
  setAdapter(createDemoAdapter());
});

function Harness({
  timeframe,
  tick,
  limit,
}: {
  timeframe: Timeframe;
  tick?: { bid: number; ask: number; timestamp: number };
  limit?: number;
}) {
  const { data: candles = [] } = useCandles(SYMBOL, timeframe, limit);
  return (
    <ChartPanel
      candles={candles}
      selectedSymbol={SYMBOL}
      timeframe={timeframe}
      isDark
      activeIndicators={[]}
      drawingTool="none"
      drawings={[]}
      onAddDrawing={() => {}}
      positions={[]}
      orders={[]}
      pipDigits={5}
      tick={tick}
    />
  );
}

function renderHarness(ui: React.ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrap = (next: React.ReactElement) => (
    <QueryClientProvider client={client}>{next}</QueryClientProvider>
  );
  return { ...render(wrap(ui)), wrap };
}

/** The candle series is the one that receives objects with OHLC fields. */
function candleSeriesUpdates() {
  return chart.series
    .filter((series) =>
      series.setData.mock.calls.some(([bars]) =>
        Array.isArray(bars) && bars.length > 0 && "open" in (bars[0] as object),
      ),
    )
    .flatMap((series) => series.update.mock.calls);
}

describe("a timeframe switch never shows the previous timeframe's bar", () => {
  it("clears the old series and ignores ticks until the new data lands", async () => {
    const { rerender, wrap } = renderHarness(<Harness timeframe="5m" />);

    await waitFor(() => expect(pending.has("5m")).toBe(true));
    pending.get("5m")!(fiveMinuteCandles);

    // The 5m chart is up, showing its last bar.
    await waitFor(() => expect(screen.getByText("110.00000")).toBeInTheDocument());
    expect(screen.getByText("5 minutes")).toBeInTheDocument();

    // Click 5m → 1h: the fetch is deferred, so this is the window in which the
    // old series used to stay on screen under the new label.
    rerender(wrap(<Harness timeframe="1h" />));
    expect(screen.getByText("1 hour")).toBeInTheDocument();

    // Nothing that belongs to the 5m bar may be under the 1h label.
    expect(screen.queryByText("110.00000")).toBeNull();
    expect(screen.queryByText("85.00000")).toBeNull();
    expect(screen.queryByText("100.00000")).toBeNull();

    // A tick inside the window must not create a bar seeded from the old close.
    const beforeTick = candleSeriesUpdates().length;
    rerender(wrap(<Harness timeframe="1h" tick={{ bid: 244, ask: 246, timestamp: 1_700_000_500_000 }} />));
    expect(candleSeriesUpdates()).toHaveLength(beforeTick);

    // When the 1h data lands the last bar is the server's, not a seeded one.
    await waitFor(() => expect(pending.has("1h")).toBe(true));
    pending.get("1h")!(hourCandles);
    await waitFor(() => expect(screen.getByText("240.00000")).toBeInTheDocument());
    expect(screen.getByText("200.00000")).toBeInTheDocument();
  });

  it("reads drawing defaults once, not on every tick", async () => {
    vi.stubEnv("VITE_OCD", "1");
    const reads: string[] = [];
    installAdapter(reads);

    const { rerender, wrap } = renderHarness(<Harness timeframe="5m" />);
    await waitFor(() => expect(pending.has("5m")).toBe(true));
    pending.get("5m")!(fiveMinuteCandles);
    await waitFor(() => expect(screen.getByText("110.00000")).toBeInTheDocument());
    const afterMount = reads.length;

    // Each tick re-renders the panel. `useRef(getStyleDefaults())` read the kv
    // store on every one of those renders: 377 GETs for a missing key in 60 s
    // (docs/diagnostics/2026-12-07-ui.md, 28.6).
    for (let index = 0; index < 5; index += 1) {
      rerender(
        wrap(
          <Harness
            timeframe="5m"
            tick={{ bid: 100 + index, ask: 101 + index, timestamp: 1_700_000_400_000 + index }}
          />,
        ),
      );
    }
    expect(reads).toHaveLength(afterMount);
  });

  it("keeps the bars while a deeper window of the same view loads", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result, rerender } = renderHook(
      ({ limit }: { limit: number }) => useCandles(SYMBOL, "5m", limit),
      { wrapper, initialProps: { limit: 100 } },
    );

    await waitFor(() => expect(pending.has("5m")).toBe(true));
    pending.get("5m")!(fiveMinuteCandles);
    await waitFor(() => expect(result.current.data).toHaveLength(2));

    // The firstPaint → deep-limit fetch is the case placeholder data exists for.
    rerender({ limit: 500 });
    expect(result.current.data).toHaveLength(2);
  });
});

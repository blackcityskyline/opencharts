import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IChartApi, SeriesAttachedParameter, Time } from "lightweight-charts";

import {
  MAX_BUBBLES,
  mergeBubbles,
  popoverRows,
  visibleBubbles,
} from "@/lib/chart-plugins/news-bubbles/bubbles";
import { NewsBubbles } from "@/lib/chart-plugins/news-bubbles/primitive";
import { useNewsBubbles } from "@/lib/chart-plugins/news-bubbles/useNewsBubbles";
import { updateChartPreferences } from "@/hooks/useChartPreferences.ts";
import type { CalendarEvent } from "@/ocd/calendar.ts";

function event(overrides: Partial<CalendarEvent>): CalendarEvent {
  return {
    id: Math.random().toString(16).slice(2),
    ts: 1_000,
    tsKind: "time",
    currency: "USD",
    title: "CPI m/m",
    impact: "high",
    forecast: "0.3%",
    previous: "0.2%",
    actual: "",
    source: "week",
    ...overrides,
  };
}

const COLORS = {
  high: "#ff0000",
  medium: "#ffaa00",
  low: "#999999",
  holiday: "#777777",
  text: "#ffffff",
  background: "#111111",
  border: "#333333",
};

function fakeChart(host: HTMLElement, clicks: { handler?: (param: unknown) => void } = {}) {
  return {
    chartElement: () => host,
    subscribeClick: (handler: (param: unknown) => void) => {
      clicks.handler = handler;
    },
    unsubscribeClick: vi.fn(),
    timeScale: () => ({
      getVisibleRange: () => ({ from: 0, to: 10_000 }),
      timeToCoordinate: (time: Time) => Number(time) - 1_000,
    }),
  } as unknown as IChartApi;
}

function attach(primitive: NewsBubbles, chart: IChartApi) {
  primitive.attached({
    chart,
    series: {} as never,
    requestUpdate: () => undefined,
  } as unknown as SeriesAttachedParameter<Time>);
}

beforeEach(() => {
  localStorage.clear();
  updateChartPreferences({
    timezone: "utc",
    calendarEnabled: true,
    calendarShowOnChart: true,
    calendarCurrencies: [],
    calendarImpacts: ["high", "medium", "low", "holiday"],
  });
  document.body.innerHTML = "";
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("bubble layout", () => {
  it("merges events in the same minute and keeps the strongest impact", () => {
    const bubbles = mergeBubbles([
      event({ ts: 1_000, impact: "low", currency: "USD" }),
      event({ ts: 1_019, impact: "high", currency: "EUR", title: "PMI" }),
      event({ ts: 1_100, impact: "medium", title: "Retail sales" }),
    ]);
    expect(bubbles).toHaveLength(2);
    expect(bubbles[0]!.time).toBe(960);
    expect(bubbles[0]!.events).toHaveLength(2);
    expect(bubbles[0]!.impact).toBe("high");
    expect(bubbles[0]!.currencies).toEqual(["USD", "EUR"]);
    expect(bubbles[1]!.time).toBe(1_080);
  });

  it("draws only the visible range and caps the count", () => {
    const many = Array.from({ length: MAX_BUBBLES + 5 }, (_, index) =>
      event({ ts: 2_000 + index * 60, title: `Event ${index}` }),
    );
    const visible = visibleBubbles(many, 0, 100_000);
    expect(visible.bubbles).toHaveLength(MAX_BUBBLES);
    expect(visible.capped).toBe(true);

    expect(visibleBubbles(many, 0, 1_979).bubbles).toHaveLength(0);
    expect(visibleBubbles(many, 1_980, 2_000).bubbles).toHaveLength(1);
  });

  it("formats the popover rows in the chart timezone", () => {
    const rows = popoverRows(event({ ts: 1_060, forecast: "", actual: "0.4%" }), "UTC");
    expect(rows).toContainEqual(["Time", "00:17:40"]);
    expect(rows).toContainEqual(["Forecast", "--"]);
    expect(rows).toContainEqual(["Actual", "0.4%"]);
  });
});

describe("NewsBubbles primitive", () => {
  it("places a bubble at its time and opens the popover on click", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const clicks: { handler?: (param: unknown) => void } = {};
    const chart = fakeChart(host, clicks);
    const shown: CalendarEvent[] = [];
    const primitive = new NewsBubbles({
      events: [event({ ts: 1_060, title: "CPI m/m" })],
      timeZone: "UTC",
      colors: COLORS,
      onShowInPanel: (entry) => shown.push(entry),
    });
    attach(primitive, chart);

    expect(primitive.layout().points.map((point) => point.x)).toEqual([20]);
    expect(clicks.handler).toBeTypeOf("function");

    clicks.handler!({ point: { x: 20, y: 200 } });
    const popover = document.querySelector<HTMLElement>('[data-testid="news-popover"]');
    expect(popover).toBeTruthy();
    expect(popover!.textContent).toContain("CPI m/m");
    expect(popover!.textContent).toContain("Currency: USD");
    expect(popover!.textContent).toContain("Impact: high");
    expect(popover!.textContent).toContain("Time: 00:17");
    expect(popover!.textContent).toContain("Previous: 0.2%");
    expect(popover!.textContent).toContain("Actual: --");

    const link = [...popover!.querySelectorAll("button")].find(
      (button) => button.textContent === "Show in panel",
    );
    link!.click();
    expect(shown).toHaveLength(1);
    expect(document.querySelector('[data-testid="news-popover"]')).toBeNull();

    // A click away from every bubble closes it instead of opening another.
    clicks.handler!({ point: { x: 20, y: 200 } });
    expect(document.querySelector('[data-testid="news-popover"]')).toBeTruthy();
    clicks.handler!({ point: { x: 400, y: 200 } });
    expect(document.querySelector('[data-testid="news-popover"]')).toBeNull();
    primitive.destroy();
  });

  it("ignores clicks far above the bubble row", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const clicks: { handler?: (param: unknown) => void } = {};
    const primitive = new NewsBubbles({
      events: [event({ ts: 1_060, title: "CPI" })],
      timeZone: "UTC",
      colors: COLORS,
    });
    attach(primitive, fakeChart(host, clicks));
    const context = {
      scale: () => undefined,
      beginPath: () => undefined,
      arc: () => undefined,
      fill: () => undefined,
      fillText: () => undefined,
    };
    const scope = {
      context,
      mediaSize: { width: 400, height: 300 },
      bitmapSize: { width: 400, height: 300 },
      horizontalPixelRatio: 1,
      verticalPixelRatio: 1,
    };
    primitive
      .paneViews()[0]!
      .renderer()!
      .draw({ useBitmapCoordinateSpace: (callback: (value: unknown) => void) => callback(scope) } as never);

    clicks.handler!({ point: { x: 20, y: 200 } });
    expect(document.querySelector('[data-testid="news-popover"]')).toBeNull();
    clicks.handler!({ point: { x: 20, y: 291 } });
    expect(document.querySelector('[data-testid="news-popover"]')).toBeTruthy();
    primitive.destroy();
  });

  it("says more than one event when a minute merged", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const clicks: { handler?: (param: unknown) => void } = {};
    const primitive = new NewsBubbles({
      events: [event({ ts: 1_060, title: "CPI" }), event({ ts: 1_070, title: "PMI" })],
      timeZone: "UTC",
      colors: COLORS,
    });
    attach(primitive, fakeChart(host, clicks));
    clicks.handler!({ point: { x: 20, y: 100 } });
    expect(document.querySelector('[data-testid="news-popover"]')!.textContent).toContain(
      "CPI +1 more",
    );
    primitive.destroy();
  });
  it("unsubscribes its click handler in destroy even without detached", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const clicks: { handler?: (param: unknown) => void } = {};
    const chart = fakeChart(host, clicks);
    const primitive = new NewsBubbles({
      events: [event({ ts: 1_060, title: "CPI" })],
      timeZone: "UTC",
      colors: COLORS,
    });
    attach(primitive, chart);
    primitive.destroy();
    expect((chart as unknown as { unsubscribeClick: ReturnType<typeof vi.fn> }).unsubscribeClick).toHaveBeenCalledTimes(1);
    expect(clicks.handler).toBeDefined();
  });
});

describe("the layer's off switch", () => {
  it("reattaches bubbles to the new series when the chart is recreated", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ events: [] }), {
            status: 200,
            headers: { "content-type": "application/json" },
          }),
      ),
    );
    const first = { attachPrimitive: vi.fn(), detachPrimitive: vi.fn() };
    const second = { attachPrimitive: vi.fn(), detachPrimitive: vi.fn() };
    const seriesRef = { current: first as never };
    const base = { seriesRef, isDark: true, colors: {} as never, symbol: "EURUSD" };
    const view = renderHook(
      ({ chartEpoch }: { chartEpoch: number }) =>
        useNewsBubbles({ ...base, chartEpoch }),
      { initialProps: { chartEpoch: 0 } },
    );
    await waitFor(() => expect(first.attachPrimitive).toHaveBeenCalled());

    seriesRef.current = second as never;
    view.rerender({ chartEpoch: 1 });
    await waitFor(() => expect(second.attachPrimitive).toHaveBeenCalled());
    expect(first.detachPrimitive).toHaveBeenCalled();
    view.unmount();
  });
  it("attaches nothing unless Show on chart is on", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () =>
          new Response(JSON.stringify({ events: [] }), {
            status: 200,
            headers: { "content-type": "application/json" },
          }),
      ),
    );
    const series = { attachPrimitive: vi.fn(), detachPrimitive: vi.fn() };
    const seriesRef = { current: series as never };
    const options = { seriesRef, isDark: true, colors: {} as never, symbol: "EURUSD" };
    updateChartPreferences({ calendarShowOnChart: false });
    const view = renderHook(() => useNewsBubbles(options));
    await waitFor(() => expect(series.attachPrimitive).not.toHaveBeenCalled());

    updateChartPreferences({ calendarShowOnChart: true });
    view.rerender();
    await waitFor(() => expect(series.attachPrimitive).toHaveBeenCalled());

    // Turning the calendar off takes the layer away again.
    updateChartPreferences({ calendarEnabled: false });
    view.rerender();
    await waitFor(() => expect(series.detachPrimitive).toHaveBeenCalled());
    view.unmount();
  });
});

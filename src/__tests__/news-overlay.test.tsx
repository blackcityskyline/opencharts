import { act, renderHook, waitFor } from "@testing-library/react";
import type { IChartApi } from "lightweight-charts";
import { afterEach, describe, expect, it, vi } from "vitest";

const events = vi.hoisted(() => [
  {
    id: "ev1",
    time: new Date(Date.now() + 3_600_000).toISOString(),
    currency: "USD",
    impact: "high" as const,
    event: "CPI m/m",
  },
]);

vi.mock("../services/queries.ts", () => ({
  useEconomicCalendar: () => ({ data: events }),
}));

import { useNewsOverlay } from "../pages/trading/useNewsOverlay.ts";
import { useAuthStore } from "../services/store.tsx";

function fakeChart(x: number) {
  const timeToCoordinate = vi.fn(() => x);
  return {
    timeToCoordinate,
    chart: {
      timeScale: () => ({
        timeToCoordinate,
        subscribeVisibleLogicalRangeChange: vi.fn(),
        unsubscribeVisibleLogicalRangeChange: vi.fn(),
      }),
    } as unknown as IChartApi,
  };
}

afterEach(() => {
  useAuthStore.setState({ user: null });
  localStorage.clear();
  vi.unstubAllGlobals();
});

describe("news overlay markers", () => {
  it("mounts markers on the new chart after the chart is recreated", async () => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
    const container = document.createElement("div");
    container.getBoundingClientRect = () =>
      ({ width: 200, height: 300, top: 0, left: 0, right: 200, bottom: 300 }) as DOMRect;
    document.body.appendChild(container);
    const containerRef = { current: container };
    const first = fakeChart(40);
    const second = fakeChart(90);
    const chartRef = { current: first.chart };

    const view = renderHook(
      ({ epoch }: { epoch: number }) =>
        useNewsOverlay(containerRef, chartRef, "EURUSD", true, [], epoch),
      { initialProps: { epoch: 0 } },
    );

    await waitFor(() =>
      expect(container.querySelector('[title="CPI m/m (USD)"]')).not.toBeNull(),
    );
    expect(first.timeToCoordinate).toHaveBeenCalled();

    chartRef.current = second.chart;
    view.rerender({ epoch: 1 });
    await waitFor(() => expect(second.timeToCoordinate).toHaveBeenCalled());
    expect(container.querySelector('[title="CPI m/m (USD)"]')).toBeTruthy();
    view.unmount();
  });
});

describe("news overlay preferences", () => {
  it("keeps each signed-in user's config separate", () => {
    const container = document.createElement("div");
    const containerRef = { current: container };
    const chartRef = { current: null };
    useAuthStore.setState({ user: { id: "u1" } as never });
    const first = renderHook(() =>
      useNewsOverlay(containerRef, chartRef, "EURUSD", true, []),
    );
    act(() => {
      first.result.current.setNewsConfig((config) => ({
        ...config,
        showMedium: true,
        lineColor: "#123456",
      }));
    });
    first.unmount();

    useAuthStore.setState({ user: { id: "u2" } as never });
    const second = renderHook(() =>
      useNewsOverlay(containerRef, chartRef, "EURUSD", true, []),
    );
    expect(second.result.current.newsConfig.showMedium).toBe(false);
    expect(second.result.current.newsConfig.lineColor).not.toBe("#123456");
    second.unmount();
  });

  it("validates stored fields and falls back to safe defaults", () => {
    const container = document.createElement("div");
    const containerRef = { current: container };
    const chartRef = { current: null };
    localStorage.setItem(
      "newsOverlayConfig",
      JSON.stringify({
        enabled: "yes",
        lineColor: "red",
        showPast: false,
        showFuture: true,
        showHigh: "no",
        showMedium: true,
        showLow: 1,
      }),
    );
    const view = renderHook(() =>
      useNewsOverlay(containerRef, chartRef, "EURUSD", true, []),
    );
    expect(view.result.current.newsConfig).toMatchObject({
      enabled: true,
      lineColor: "#ef4444",
      showPast: false,
      showFuture: true,
      showHigh: true,
      showMedium: true,
      showLow: false,
    });
    view.unmount();
  });
});

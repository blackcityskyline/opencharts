import { renderHook, waitFor } from "@testing-library/react";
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
      expect(container.querySelectorAll("div").length).toBeGreaterThan(0),
    );
    expect(first.timeToCoordinate).toHaveBeenCalled();

    chartRef.current = second.chart;
    view.rerender({ epoch: 1 });
    await waitFor(() => expect(second.timeToCoordinate).toHaveBeenCalled());
    expect(container.querySelector('[title="CPI m/m (USD)"]')).toBeTruthy();
    view.unmount();
  });
});

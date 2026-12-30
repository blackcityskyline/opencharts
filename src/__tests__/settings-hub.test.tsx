import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsHub } from "@/pages/trading/SettingsHub";
import { TradingGuard } from "@/ocd/TradingGuard";
import { ChartPanel } from "@/pages/trading/ChartPanel";
import { createDemoAdapter } from "@/adapter/demo.ts";
import { setAdapter } from "@/adapter/registry.ts";
import { useAuthStore } from "@/services/store.tsx";
import { setAuth } from "@/ocd/auth";

vi.mock("lightweight-charts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const scale = () => ({ applyOptions: vi.fn(), width: () => 0, options: () => ({}) });
  const series = () => ({
    setData: vi.fn(),
    update: vi.fn(),
    data: () => [],
    barsInLogicalRange: vi.fn(() => ({ barsBefore: 0, barsAfter: 0 })),
    applyOptions: vi.fn(),
    priceScale: scale,
    priceToCoordinate: (price: number) => price * 100,
    coordinateToPrice: (y: number) => y / 100,
    priceFormatter: () => ({ format: (price: number) => price.toFixed(5) }),
    createPriceLine: vi.fn(() => ({})),
    removePriceLine: vi.fn(),
    attachPrimitive: vi.fn(),
    detachPrimitive: vi.fn(),
    setMarkers: vi.fn(),
    options: () => ({}),
  });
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
    const timeScale = {
      applyOptions: vi.fn(),
      width: () => 800,
      height: () => 0,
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
      resetTimeScale: vi.fn(),
    };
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
      timeScale: () => timeScale,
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

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function stubTradingServer() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/me")) return json({ ok: true, auth: "session", user_id: 1 });
      if (url.endsWith("/api/trading/state")) {
        return json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 });
      }
      if (url.endsWith("/api/accounts")) return json([]);
      if (url.endsWith("/api/proxies")) return json([]);
      if (url.endsWith("/api/api-tokens")) return json([]);
      if (url.endsWith("/api/trading/script-requests")) return json([]);
      if (url.endsWith("/api/trading/scripts")) return json([]);
      if (url.endsWith("/api/trading/scripts/armed")) return json({ armed: [] });
      return json({ error: { message: "not found" } }, 404);
    }),
  );
}

beforeEach(() => {
  localStorage.clear();
  useAuthStore.setState({ user: null });
  setAuth(null);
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
  setAdapter(createDemoAdapter());
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  setAdapter(createDemoAdapter());
  setAuth(null);
  useAuthStore.setState({ user: null });
  localStorage.clear();
});

function hubProps() {
  return {
    open: true,
    onClose: vi.fn(),
    isDark: true,
  };
}

describe("SettingsHub shell (74.1)", () => {
  it("selects initialSection and groups the left list", () => {
    vi.stubEnv("VITE_OCD", "1");
    render(<SettingsHub {...hubProps()} initialSection="colors" />);

    expect(screen.getByRole("heading", { name: "Colors" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Colors" }).getAttribute("aria-current")).toBe(
      "page",
    );
    for (const heading of ["Chart", "Data", "Journal and strategy", "Access"]) {
      expect(screen.getAllByText(heading).length).toBeGreaterThan(0);
    }
    for (const section of [
      "Appearance",
      "Trading",
      "Events",
      "Calendar",
      "Challenge",
      "Data",
      "Sources",
      "Journal",
      "Strategy",
      "Profile and security",
      "Trading accounts",
      "Tokens",
      "Drafts",
      "Scripts",
      "About",
    ]) {
      expect(screen.getAllByRole("button", { name: section }).length).toBeGreaterThan(0);
    }
    const nav = screen.getByRole("navigation", { name: "Settings sections" });
    expect(within(nav).queryByText("Account")).toBeNull();
    expect(within(nav).queryByRole("button", { name: "Accounts" })).toBeNull();
  });

  it("hides sections that do not exist in this build and keeps Hyperliquid rules", () => {
    vi.stubEnv("VITE_OCD", "0");
    setAdapter({ ...createDemoAdapter(), name: "hyperliquid" });
    render(<SettingsHub {...hubProps()} initialSection="appearance" />);

    for (const hidden of [
      "Profile and security",
      "Trading accounts",
      "Tokens",
      "Drafts",
      "Scripts",
      "Data",
      "Sources",
      "Journal",
      "Challenge",
    ]) {
      expect(screen.queryByRole("button", { name: hidden })).toBeNull();
    }
    for (const visible of ["Appearance", "Colors", "Trading", "Events", "Calendar", "Strategy", "About"]) {
      expect(screen.getByRole("button", { name: visible })).toBeTruthy();
    }
  });

  it("closes on Escape and on a backdrop click", () => {
    vi.stubEnv("VITE_OCD", "0");
    const onClose = vi.fn();
    const view = render(<SettingsHub {...hubProps()} onClose={onClose} />);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("settings-hub-backdrop"));
    expect(onClose).toHaveBeenCalledTimes(2);

    view.rerender(<SettingsHub {...hubProps()} onClose={onClose} open={false} />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("remembers the last open section per viewer", () => {
    vi.stubEnv("VITE_OCD", "0");
    useAuthStore.setState({ user: { id: "u1" } as never });
    const first = render(<SettingsHub {...hubProps()} initialSection="appearance" />);
    fireEvent.click(screen.getByRole("button", { name: "Colors" }));
    expect(screen.getByRole("button", { name: "Colors" }).getAttribute("aria-current")).toBe(
      "page",
    );
    first.unmount();

    const again = render(<SettingsHub {...hubProps()} />);
    expect(screen.getByRole("button", { name: "Colors" }).getAttribute("aria-current")).toBe(
      "page",
    );
    again.unmount();

    useAuthStore.setState({ user: { id: "u2" } as never });
    render(<SettingsHub {...hubProps()} />);
    expect(screen.getByRole("button", { name: "Appearance" }).getAttribute("aria-current")).toBe(
      "page",
    );
  });
});

describe("SettingsHub entry points (74.1)", () => {
  it("opens from the top-bar button at Trading accounts", async () => {
    vi.stubEnv("VITE_OCD", "1");
    stubTradingServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await user.click(await screen.findByRole("button", { name: "Trading settings" }));
    expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "Trading accounts" }).getAttribute("aria-current"),
    ).toBe("page");
    expect(screen.getByRole("heading", { name: "Trading accounts" })).toBeTruthy();
  });

  it("opens the same component from the chart's right-click menu", async () => {
    vi.stubEnv("VITE_OCD", "0");
    const user = userEvent.setup();
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <ChartPanel
          candles={[]}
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

    const surface = document.querySelector("[data-chart-surface]");
    expect(surface).not.toBeNull();
    fireEvent.contextMenu(surface!, { clientX: 40, clientY: 40 });
    await user.click(await screen.findByRole("button", { name: /Chart Settings/ }));
    expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Appearance" }).getAttribute("aria-current")).toBe(
      "page",
    );
  });
});

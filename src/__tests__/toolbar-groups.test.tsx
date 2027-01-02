import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChartToolbar, type ChartToolbarProps } from "@/pages/trading/ChartToolbar";
import { createInstance } from "@/lib/indicator-plugins/instances";

/**
 * 75.3: the action list of the old ChartToolbar, extracted mechanically from
 * the pre-rework source with:
 *   grep -oE '(title|aria-label|tooltip|label)="[^"]+"' ChartToolbar.tsx
 * plus the DRAWING_TOOLS and CHART_PLUGIN_ITEMS labels. Every entry must stay
 * reachable after the top bar is grouped into dropdowns.
 */
const OLD_CHART_TOOLBAR_ACTIONS = [
  "Replay Mode",
  "Chart interval",
  "Add this interval",
  "Indicators",
  "Chart Plugins",
  "Drawing Tools",
  "Replay",
  "Custom interval size",
  "Custom interval unit",
  "Order Panel",
  "Depth of Market",
  "Positions",
  "Watchlist",
  "Alerts",
  "News",
  "TradingView Analysis",
  "Crosshair Highlight",
  "Session Highlighting",
  "Session Breaks",
  "Bands Indicator",
  "OHLCV Tooltip",
  "Delta Tooltip",
  "Horizontal Line",
  "Trendline",
  "Fibonacci",
  "Rectangle",
  "Ray",
  "Extended Line",
  "Vertical Line",
  "Parallel Channel",
  "Fib Extension",
  "Ellipse",
  "Arrow",
  "Triangle",
  "Text",
  "Long Position",
  "Short Position",
  "Measure",
  "Stay in drawing mode",
  "Chart layout templates",
  "Add template",
  "Settings",
  "Remove",
  "Set name",
  "Chart snapshot",
  "Download image",
  "Copy image",
  "Copy link",
] as const;

type Surface = "timeframe" | "indicators" | "drawing" | "alerts" | "view" | "template" | "snapshot";

const SURFACE: Record<(typeof OLD_CHART_TOOLBAR_ACTIONS)[number], Surface> = {
  "Replay Mode": "alerts",
  Replay: "alerts",
  "Chart interval": "timeframe",
  "Add this interval": "timeframe",
  "Custom interval size": "timeframe",
  "Custom interval unit": "timeframe",
  Indicators: "indicators",
  "Chart layout templates": "indicators",
  "Set name": "indicators",
  Settings: "indicators",
  Remove: "indicators",
  "Add template": "template",
  "Drawing Tools": "drawing",
  "Chart Plugins": "drawing",
  "Stay in drawing mode": "drawing",
  "Crosshair Highlight": "drawing",
  "Session Highlighting": "drawing",
  "Session Breaks": "drawing",
  "Bands Indicator": "drawing",
  "OHLCV Tooltip": "drawing",
  "Delta Tooltip": "drawing",
  "Horizontal Line": "drawing",
  Trendline: "drawing",
  Fibonacci: "drawing",
  Rectangle: "drawing",
  Ray: "drawing",
  "Extended Line": "drawing",
  "Vertical Line": "drawing",
  "Parallel Channel": "drawing",
  "Fib Extension": "drawing",
  Ellipse: "drawing",
  Arrow: "drawing",
  Triangle: "drawing",
  Text: "drawing",
  "Long Position": "drawing",
  "Short Position": "drawing",
  Measure: "drawing",
  "Order Panel": "view",
  "Depth of Market": "view",
  Positions: "view",
  Watchlist: "view",
  Alerts: "alerts",
  News: "view",
  "TradingView Analysis": "view",
  "Chart snapshot": "view",
  "Download image": "snapshot",
  "Copy image": "snapshot",
  "Copy link": "snapshot",
};

function props(patch: Partial<ChartToolbarProps> = {}): ChartToolbarProps {
  return {
    selectedSymbol: "EURUSD",
    symbols: [{ name: "EURUSD", displayName: "Euro / Dollar" }],
    onSymbolChange: () => undefined,
    timeframe: "15m",
    onTimeframeChange: () => undefined,
    activeIndicators: [],
    onToggleIndicator: () => undefined,
    onRemoveIndicator: () => undefined,
    onUpdateIndicatorParams: () => undefined,
    onUpdateIndicatorPane: () => undefined,
    showIndicatorMenu: false,
    onToggleIndicatorMenu: () => undefined,
    drawingTool: "none",
    onDrawingTool: () => undefined,
    drawings: [],
    onClearDrawings: () => undefined,
    rightPanel: "order",
    onRightPanel: () => undefined,
    showRightPanel: true,
    onToggleRightPanel: () => undefined,
    replayAccountId: "acc-1",
    onToggleReplaySetup: () => undefined,
    onSetIndicators: () => undefined,
    onSetPlugins: () => undefined,
    ...patch,
  };
}

function renderToolbar(patch: Partial<ChartToolbarProps> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ChartToolbar {...props(patch)} />
    </QueryClientProvider>,
  );
}

function setWindowWidth(width: number) {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: width });
}

const originalWidth = window.innerWidth;

beforeEach(() => {
  localStorage.clear();
  setWindowWidth(1440);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response("[]", { status: 200, headers: { "content-type": "application/json" } })),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  setWindowWidth(originalWidth);
});

describe("top bar dropdown groups (75.3)", () => {
  it("keeps every old ChartToolbar action reachable", async () => {
    const user = userEvent.setup();
    const indicator = createInstance("TT_EMA")!;

    // Direct row controls keep their own dropdowns.
    const direct = renderToolbar();
    await user.click(screen.getByTitle("Chart interval"));
    expect(screen.getByTitle("Add this interval")).toBeTruthy();
    expect(screen.getByLabelText("Custom interval size")).toBeTruthy();
    expect(screen.getByLabelText("Custom interval unit")).toBeTruthy();
    direct.unmount();

    const indicators = renderToolbar({ activeIndicators: [indicator] });
    await user.click(screen.getByRole("button", { name: "Indicators" }));
    await screen.findByTitle("Chart layout templates", {}, { timeout: 5_000 });
    await screen.findByTitle("Settings", {}, { timeout: 5_000 });
    await screen.findByTitle("Remove", {}, { timeout: 5_000 });
    for (const label of OLD_CHART_TOOLBAR_ACTIONS.filter((a) => SURFACE[a] === "indicators")) {
      if (label === "Indicators") {
        expect(screen.getByRole("button", { name: "Indicators" })).toBeTruthy();
      } else if (label === "Chart layout templates") {
        expect(screen.getByTitle("Chart layout templates")).toBeTruthy();
      } else if (label === "Set name") {
        expect(screen.getByLabelText("Set name")).toBeTruthy();
      } else {
        expect(screen.getByTitle(label)).toBeTruthy();
      }
    }
    await user.click(screen.getByTitle("Chart layout templates"));
    expect(await screen.findByText("Add template")).toBeTruthy();
    indicators.unmount();

    const drawing = renderToolbar();
    await user.click(screen.getByRole("button", { name: "Drawing" }));
    for (const label of OLD_CHART_TOOLBAR_ACTIONS.filter((a) => SURFACE[a] === "drawing")) {
      expect(screen.getByText(label)).toBeTruthy();
    }
    drawing.unmount();

    const alerts = renderToolbar();
    await user.click(screen.getByRole("button", { name: "Replay" }));
    const replayMenu = screen.getByRole("menu", { name: "Replay" });
    expect(within(replayMenu).getByRole("menuitem", { name: "Replay" })).toBeTruthy();
    expect(within(replayMenu).getByTitle("Replay Mode")).toBeTruthy();
    expect(within(replayMenu).queryByRole("menuitem", { name: /Alerts/ })).toBeNull();
    alerts.unmount();

    const panels = renderToolbar();
    await user.click(screen.getByRole("button", { name: "Sidebar" }));
    const sidebar = screen.getByRole("menu", { name: "Sidebar" });
    for (const label of [
      "Orders panel",
      "Depth of Market",
      "Positions",
      "Watchlist",
      "Alerts",
      "News",
      "Calendar",
      "Accounts",
      "TradingView Analysis",
      "Objects",
    ]) {
      expect(within(sidebar).getByRole("menuitem", { name: label })).toBeTruthy();
    }
    panels.unmount();

    const view = renderToolbar();
    await user.click(screen.getByRole("button", { name: "Layout and view" }));
    const snapshot = await screen.findByRole("button", { name: "Chart snapshot" });
    expect(snapshot).toBeTruthy();
    expect(screen.getByText("Zen")).toBeTruthy();
    expect(screen.getByText("Fullscreen")).toBeTruthy();
    expect(screen.getByText("Theme")).toBeTruthy();
    await user.click(snapshot);
    for (const label of OLD_CHART_TOOLBAR_ACTIONS.filter((a) => SURFACE[a] === "snapshot")) {
      expect(screen.getByText(label)).toBeTruthy();
    }
    view.unmount();
  });

  it("opens on click, closes on Escape and on outside click", async () => {
    const user = userEvent.setup();
    renderToolbar();
    await user.click(screen.getByRole("button", { name: "Drawing" }));
    expect(screen.getByRole("menu", { name: "Drawing" })).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "Drawing" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "Drawing" }));
    expect(screen.getByRole("menu", { name: "Drawing" })).toBeTruthy();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("menu", { name: "Drawing" })).toBeNull();
  });

  it("is keyboard operable: open, move, activate and close", () => {
    const onDrawingTool = vi.fn();
    renderToolbar({ onDrawingTool });
    const trigger = screen.getByRole("button", { name: "Drawing" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const menu = screen.getByRole("menu", { name: "Drawing" });
    expect(menu).toBeTruthy();
    const items = within(menu).getAllByRole("menuitem");
    expect(items[0]).toHaveTextContent("Horizontal Line");
    expect(items[0]).toHaveTextContent("Alt+H");
    expect(document.activeElement).toBe(items[0]);
    fireEvent.keyDown(menu, { key: "ArrowDown" });
    expect(document.activeElement).toBe(items[1]);
    fireEvent.keyDown(menu, { key: "Enter" });
    expect(onDrawingTool).toHaveBeenCalledWith("trendline");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "Drawing" })).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("shows shortcuts beside menu items and keeps old hotkeys wired", async () => {
    const user = userEvent.setup();
    renderToolbar();
    await user.click(screen.getByRole("button", { name: "Drawing" }));
    expect(screen.getByText("Alt+H")).toBeTruthy();
    expect(screen.getByText("Alt+T")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    await user.click(screen.getByRole("button", { name: "Layout and view" }));
    expect(screen.getByText("Shift+Z")).toBeTruthy();
  });

  it("collapses secondary groups into an overflow dropdown at 900 px", async () => {
    const user = userEvent.setup();
    setWindowWidth(900);
    renderToolbar();
    expect(screen.getByRole("button", { name: "Indicators" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Drawing" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Replay" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Layout and view" })).toBeNull();
    const overflow = screen.getByRole("button", { name: "More actions" });
    await user.click(overflow);
    const menu = screen.getByRole("menu", { name: "More actions" });
    expect(within(menu).getByRole("menuitem", { name: "Replay" })).toBeTruthy();
    expect(within(menu).getByText("Zen")).toBeTruthy();
  });
});

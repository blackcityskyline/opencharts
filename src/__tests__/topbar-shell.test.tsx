import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ChartToolbar, type ChartToolbarProps } from "@/pages/trading/ChartToolbar";
import { ModeSwitcher } from "@/pages/trading/WorkspaceMode";

/**
 * Section 80.1: the two-row top bar, one mode menu, icon-only action groups
 * and the sidebar toggle. The old long text buttons are gone and Settings is
 * not a mode.
 */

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

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response("[]", { status: 200, headers: { "content-type": "application/json" } })),
  );
});

describe("two-row top bar", () => {
  it("has exactly two 36 px rows and no third row", () => {
    renderToolbar();
    const rows = screen.getAllByTestId(/^topbar-row-/);
    expect(rows).toHaveLength(2);
    expect(screen.getByTestId("topbar-row-1").className).toContain("h-9");
    expect(screen.getByTestId("topbar-row-2").className).toContain("h-9");
  });

  it("puts tabs and plus on the left, search, lock, notifications and Settings last on the right", () => {
    renderToolbar();
    const row1 = screen.getByTestId("topbar-row-1");
    expect(within(row1).getByTestId("workspace-tabs")).toBeTruthy();
    expect(within(row1).getByRole("button", { name: "New tab" })).toBeTruthy();
    const search = within(row1).getByRole("button", { name: "Search" });
    expect(search.getAttribute("title")).toContain("Ctrl+K");
    expect(within(row1).getByRole("button", { name: "Notifications" })).toBeTruthy();
    const buttons = within(row1).getAllByRole("button");
    expect(buttons[buttons.length - 1]!.getAttribute("aria-label")).toBe("Settings");
  });

  it("opens the search launcher and notifications from row 1", async () => {
    const user = userEvent.setup();
    const seen: string[] = [];
    window.addEventListener("oc:open-search", () => seen.push("search"));
    const onShowSidebar = vi.fn();
    renderToolbar({ onShowSidebar });
    await user.click(screen.getByRole("button", { name: "Search" }));
    expect(seen).toContain("search");
    await user.click(screen.getByRole("button", { name: "Notifications" }));
    expect(onShowSidebar).toHaveBeenCalledWith("alerts");
  });

  it("renders icon-only action groups with no old long text buttons", () => {
    renderToolbar();
    const row2 = screen.getByTestId("topbar-row-2");
    for (const name of ["Indicators", "Drawing", "Replay", "Layout and view", "Sidebar"]) {
      const button = within(row2).getByRole("button", { name });
      expect(button.textContent?.trim() ?? "").toBe("");
      expect(button.getAttribute("title")).toBeTruthy();
    }
    for (const old of ["Indicators and templates", "Drawing and layers", "Alerts and replay", "View"]) {
      expect(screen.queryByRole("button", { name: old })).toBeNull();
    }
  });

  it("keeps Alerts out of Replay and reachable from the Sidebar", async () => {
    const user = userEvent.setup();
    const onRightPanel = vi.fn();
    const onToggleRightPanel = vi.fn();
    renderToolbar({
      rightPanel: "order",
      onRightPanel,
      onToggleRightPanel,
      showRightPanel: false,
    });
    await user.click(screen.getByRole("button", { name: "Replay" }));
    const replay = screen.getByRole("menu", { name: "Replay" });
    expect(within(replay).queryByRole("menuitem", { name: /Alerts/ })).toBeNull();
    fireEvent.keyDown(window, { key: "Escape" });

    await user.click(screen.getByRole("button", { name: "Sidebar" }));
    expect(onRightPanel).toHaveBeenCalledWith("alerts");
    expect(onToggleRightPanel).toHaveBeenCalledTimes(1);
  });

  it("shows the last three timeframes as chips and the rest in the dropdown", async () => {
    const user = userEvent.setup();
    renderToolbar();
    const row2 = screen.getByTestId("topbar-row-2");
    const chips = within(row2)
      .getAllByRole("button")
      .filter((b) => /^\d+[mhdw]$/.test(b.textContent?.trim() ?? ""));
    expect(chips).toHaveLength(3);
    await user.click(within(row2).getByRole("button", { name: "Chart interval" }));
    expect(screen.getByText("1 week")).toBeTruthy();
  });

  it("offers a chart type icon menu", async () => {
    const user = userEvent.setup();
    renderToolbar();
    const trigger = screen.getByRole("button", { name: "Chart type" });
    expect(trigger.textContent?.trim()).toBe("");
    await user.click(trigger);
    expect(screen.getByRole("menu", { name: "Chart type" })).toBeTruthy();
  });
});

describe("one mode button", () => {
  it("lists exactly Trading, Lab and Journal with hotkeys", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<ModeSwitcher mode="trading" onChange={onChange} />);
    const trigger = screen.getByRole("button", { name: "Mode: Trading" });
    await user.click(trigger);
    const menu = screen.getByRole("menu", { name: "Mode" });
    const items = within(menu).getAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual([
      expect.stringContaining("Trading"),
      expect.stringContaining("Lab"),
      expect.stringContaining("Journal"),
    ]);
    expect(items).toHaveLength(3);
    expect(within(menu).queryByText("Settings")).toBeNull();
    expect(items[1]!.textContent).toContain("Alt+2");
    await user.click(items[1]!);
    expect(onChange).toHaveBeenCalledWith("lab");
  });
});

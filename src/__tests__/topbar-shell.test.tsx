import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChartToolbar, type ChartToolbarProps } from "@/pages/trading/ChartToolbar";
import { TopBar } from "@/pages/trading/TopBar";
import { ModeSwitcher } from "@/pages/trading/WorkspaceMode";
import { currentAuth, setAuth } from "@/ocd/auth";
import { useAuthStore } from "@/services/store";

/**
 * Section 80.1: the two-row top bar, the one mode button, the panels menu
 * (Sidebar) and the account menu, per docs/design/SHELL.md.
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

function renderShell(
  patch: Partial<ChartToolbarProps> = {},
  top: Partial<Parameters<typeof TopBar>[0]> = {},
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <TopBar
        modeSwitcher={<ModeSwitcher mode="trading" onChange={() => undefined} />}
        {...top}
      >
        <ChartToolbar {...props(patch)} />
      </TopBar>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  localStorage.clear();
  useAuthStore.setState({ user: null });
  setAuth(null);
  vi.stubEnv("VITE_OCD", "1");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).includes("/api/me")) {
        return new Response(JSON.stringify({ auth: currentAuth() }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (String(input).includes("/api/trading/state")) {
        return new Response(
          JSON.stringify({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response("[]", { status: 200, headers: { "content-type": "application/json" } });
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  localStorage.clear();
  useAuthStore.setState({ user: null });
  setAuth(null);
});

describe("two-row top bar (80.1)", () => {
  it("has exactly two rows and no third row", () => {
    renderShell();
    expect(screen.getAllByTestId(/^topbar-row-/)).toHaveLength(2);
    expect(screen.getByTestId("topbar-row-1")).toBeTruthy();
    expect(screen.getByTestId("topbar-row-2")).toBeTruthy();
  });

  it("puts mode, workspace, tabs, plus, search, lock and the account menu last in row 1", async () => {
    renderShell();
    const row1 = screen.getByTestId("topbar-row-1");
    expect(within(row1).getByRole("button", { name: "Mode: Trading" })).toBeTruthy();
    const controls = within(row1)
      .getAllByRole("button")
      .filter((button) => !button.closest('[role="menu"]'));
    expect(controls[0]!.getAttribute("aria-label")).toBe("Mode: Trading");
    expect(within(row1).getByRole("button", { name: "Workspace" })).toBeTruthy();
    expect(within(row1).getByTestId("workspace-tabs")).toBeTruthy();
    expect(within(row1).getByRole("button", { name: "New tab" })).toBeTruthy();
    const search = within(row1).getByRole("button", { name: "Search" });
    expect(search.getAttribute("title")).toContain("Ctrl+K");
    expect(within(row1).queryByRole("button", { name: "Notifications" })).toBeNull();
    expect(await within(row1).findByRole("button", { name: /^Trading (locked|unlocked)$/ })).toBeTruthy();
    expect(within(row1).queryByRole("button", { name: "Settings" })).toBeNull();
    expect(controls[controls.length - 1]!.getAttribute("aria-label")).toBe("Account menu");
  });

  it("opens the layout choice from + and reports the picked preset", async () => {
    const user = userEvent.setup();
    const onNewLayoutChoice = vi.fn();
    renderShell({}, { onNewLayoutChoice });
    await user.click(screen.getByRole("button", { name: "New tab" }));
    const menu = screen.getByRole("menu", { name: "New tab layout" });
    expect(within(menu).getByRole("menuitem", { name: "Single chart" })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: "Two charts side by side" })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: "Two charts stacked" })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: "Four charts" })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: "Main + two small" })).toBeTruthy();
    await user.click(within(menu).getByRole("menuitem", { name: "Two charts stacked" }));
    expect(onNewLayoutChoice).toHaveBeenCalledWith("two-stacked");
  });

  it("opens search from row 1 and alerts from the row 2 bell", async () => {
    const user = userEvent.setup();
    const seen: string[] = [];
    const onOpenSearch = vi.fn(() => seen.push("search"));
    const onOpenNotifications = vi.fn();
    renderShell({ onOpenNotifications }, { onOpenSearch });
    await user.click(screen.getByRole("button", { name: "Search" }));
    expect(onOpenSearch).toHaveBeenCalledTimes(1);
    await user.click(
      within(screen.getByTestId("topbar-row-2")).getByRole("button", { name: "Alerts" }),
    );
    expect(onOpenNotifications).toHaveBeenCalledTimes(1);
    expect(seen).toEqual(["search"]);
  });
});

describe("account menu (80.1)", () => {
  it("shows the user, the session state and every settings entry", async () => {
    const user = userEvent.setup();
    useAuthStore.setState({
      user: {
        id: "u1",
        email: "trader@example.com",
        firstName: "Ada",
        lastName: "Lovelace",
      } as never,
    });
    setAuth("session");
    const onOpenSettings = vi.fn();
    renderShell({}, { onOpenSettings });

    await user.click(screen.getByRole("button", { name: "Account menu" }));
    const menu = screen.getByRole("menu", { name: "Account" });
    expect(within(menu).getByText("Ada Lovelace")).toBeTruthy();
    expect(within(menu).getByText(/Password session/i)).toBeTruthy();

    const entries: Array<[string, string]> = [
      ["Account settings", "account"],
      ["Trading accounts", "accounts"],
      ["Data sources", "sources"],
      ["Connections and tokens", "tokens"],
      ["Scripts and agent requests", "scripts"],
    ];
    for (const [label, section] of entries) {
      const current = screen.getByRole("menu", { name: "Account" });
      await user.click(within(current).getByRole("menuitem", { name: label }));
      expect(onOpenSettings).toHaveBeenLastCalledWith(section);
      if (section !== "scripts") {
        await user.click(screen.getByRole("button", { name: "Account menu" }));
      }
    }
    await user.click(screen.getByRole("button", { name: "Account menu" }));
    const reopened = screen.getByRole("menu", { name: "Account" });
    expect(within(reopened).queryByText(/Release notes/i)).toBeNull();
    expect(within(reopened).queryByText(/Billing|referral|marketplace/i)).toBeNull();

    const mode = within(reopened).getByLabelText("Mode") as HTMLSelectElement;
    expect([...mode.options].map((option) => option.value)).toEqual(["dark", "light", "system"]);
    const theme = within(reopened).getByLabelText("Color theme") as HTMLSelectElement;
    expect(theme.options.length).toBeGreaterThanOrEqual(4);
  });

  it("opens the hotkey editor and signs out", async () => {
    const user = userEvent.setup();
    const hotkey = vi.fn();
    window.addEventListener("oc:open-hotkeys", hotkey);
    const onSignOut = vi.fn();
    renderShell({}, { onSignOut });

    await user.click(screen.getByRole("button", { name: "Account menu" }));
    await user.click(screen.getByRole("menuitem", { name: "Keyboard shortcuts" }));
    expect(hotkey).toHaveBeenCalledTimes(1);
    window.removeEventListener("oc:open-hotkeys", hotkey);

    await user.click(screen.getByRole("button", { name: "Account menu" }));
    await user.click(screen.getByRole("menuitem", { name: "Sign out" }));
    expect(onSignOut).toHaveBeenCalledTimes(1);
  });

  it("shows the open-network state in the header", async () => {
    const user = userEvent.setup();
    useAuthStore.setState({ user: { id: "u1", email: "net@example.com" } as never });
    setAuth("network");
    renderShell();
    await user.click(screen.getByRole("button", { name: "Account menu" }));
    expect(screen.getByText(/Open network/i)).toBeTruthy();
  });
});

describe("one mode button (80.1)", () => {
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
    expect(items[0]!.textContent).toContain("Alt+1");
    expect(items[1]!.textContent).toContain("Alt+2");
    expect(items[2]!.textContent).toContain("Alt+3");
    await user.click(items[1]!);
    expect(onChange).toHaveBeenCalledWith("lab");
  });

  it("opens with the keyboard and closes on Escape", async () => {
    render(<ModeSwitcher mode="trading" onChange={() => undefined} />);
    const trigger = screen.getByRole("button", { name: "Mode: Trading" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    expect(screen.getByRole("menu", { name: "Mode" })).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "Mode" })).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});

describe("chart toolbar row 2 (80.1)", () => {
  it("renders icon-only action groups with no old long labels", () => {
    renderShell();
    const row2 = screen.getByTestId("topbar-row-2");
    for (const name of ["Indicators", "Drawing", "Replay", "Alerts", "Chart settings", "Layout and view"]) {
      const button = within(row2).getByRole("button", { name });
      expect(button.textContent?.trim() ?? "").toBe("");
      expect(button.getAttribute("title")).toBeTruthy();
      expect(button.getAttribute("aria-label")).toBe(name);
    }
    const sidebar = within(row2).getByRole("button", { name: "Sidebar" });
    expect(sidebar.textContent?.trim()).toBe("Sidebar");
    for (const old of ["Indicators and templates", "Drawing and layers", "Alerts and replay", "View"]) {
      expect(screen.queryByRole("button", { name: old })).toBeNull();
    }
  });

  it("keeps Alerts out of Replay and in the Sidebar panels menu grouped by section", async () => {
    const user = userEvent.setup();
    const onRightPanel = vi.fn();
    renderShell({ onRightPanel, showRightPanel: false });

    await user.click(screen.getByRole("button", { name: "Replay" }));
    const replay = screen.getByRole("menu", { name: "Replay" });
    expect(within(replay).queryByRole("menuitem", { name: /Alerts/ })).toBeNull();
    fireEvent.keyDown(window, { key: "Escape" });

    await user.click(screen.getByRole("button", { name: "Sidebar" }));
    const sidebar = screen.getByRole("menu", { name: "Sidebar" });
    for (const section of ["Tools", "Lists", "News", "Yours", "Trading"]) {
      expect(within(sidebar).getAllByText(section).length).toBeGreaterThan(0);
    }
    const alerts = within(sidebar).getByRole("menuitem", { name: /Alerts/ });
    expect(alerts).toBeTruthy();
    expect(within(sidebar).getByRole("menuitem", { name: /Orders panel/ })).toBeTruthy();
    expect(within(sidebar).getByRole("menuitem", { name: /Positions/ })).toBeTruthy();
    expect(within(sidebar).getByRole("menuitem", { name: /Accounts/ })).toBeTruthy();
    expect(within(sidebar).getByRole("menuitem", { name: /News/ })).toBeTruthy();

    await user.click(alerts);
    expect(onRightPanel).toHaveBeenCalledWith("alerts");
    await user.click(screen.getByRole("button", { name: "Sidebar" }));
    await user.click(
      within(screen.getByRole("menu", { name: "Sidebar" })).getByRole("menuitem", {
        name: /Watchlist/,
      }),
    );
    expect(onRightPanel).toHaveBeenCalledWith("watchlist");
  });

  it("shows a pin on each sidebar panel and reports pin toggles", async () => {
    const user = userEvent.setup();
    const onTogglePinPanel = vi.fn();
    renderShell({ onTogglePinPanel });
    await user.click(screen.getByRole("button", { name: "Sidebar" }));
    const pin = screen.getByRole("button", { name: "Pin Watchlist" });
    await user.click(pin);
    expect(onTogglePinPanel).toHaveBeenCalledWith("watchlist");
    fireEvent.keyDown(window, { key: "Escape" });
  });

  it("shows the last three timeframes as chips and the rest in the dropdown", async () => {
    const user = userEvent.setup();
    const onTimeframeChange = vi.fn();
    renderShell({ onTimeframeChange });
    const row2 = screen.getByTestId("topbar-row-2");
    const chips = () =>
      within(row2)
        .getAllByRole("button")
        .filter((b) => /^\d+[mhdw]$/.test(b.textContent?.trim() ?? ""));
    expect(chips()).toHaveLength(3);

    await user.click(within(row2).getByRole("button", { name: "Chart interval" }));
    await user.click(screen.getByTitle("1 week"));
    expect(onTimeframeChange).toHaveBeenCalledWith("1w");
    await waitFor(() => {
      const labels = chips().map((chip) => chip.textContent?.trim());
      expect(labels[0]).toBe("1w");
      expect(labels).toHaveLength(3);
    });
  });

  it("offers a chart type icon menu", async () => {
    const user = userEvent.setup();
    renderShell();
    const trigger = screen.getByRole("button", { name: "Chart type" });
    expect(trigger.textContent?.trim()).toBe("");
    await user.click(trigger);
    const menu = screen.getByRole("menu", { name: "Chart type" });
    expect(within(menu).getByRole("menuitem", { name: /Candlestick/ })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: /Line/ })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: /Area/ })).toBeTruthy();
  });

  it("is keyboard operable: arrow opens, arrows move, Escape closes", () => {
    const onDrawingTool = vi.fn();
    renderShell({ onDrawingTool });
    const trigger = screen.getByRole("button", { name: "Drawing" });
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    const menu = screen.getByRole("menu", { name: "Drawing" });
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

  it("never shows a visible button label longer than 12 characters", () => {
    renderShell();
    for (const button of screen.getAllByRole("button")) {
      const label = button.textContent?.trim() ?? "";
      expect(label.length, `button label "${label}"`).toBeLessThanOrEqual(12);
    }
  });
});

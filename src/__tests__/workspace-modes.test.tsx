// @ts-expect-error node builtins are untyped in the app tsconfig
import { readFileSync } from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const labLoad = vi.hoisted(() => ({ count: 0 }));
const journalLoad = vi.hoisted(() => ({ count: 0 }));
const settingsLoad = vi.hoisted(() => ({ count: 0 }));

vi.mock("@/pages/trading/LabPanel", async () => {
  labLoad.count += 1;
  const React = await import("react");
  return {
    LabPanel: ({ chart }: { chart?: React.ReactNode }) =>
      React.createElement(React.Fragment, null, React.createElement("div", null, "Lab accounts"), chart),
  };
});
vi.mock("@/pages/trading/OcdJournalPanel", async () => {
  journalLoad.count += 1;
  const React = await import("react");
  return { OcdJournalPanel: () => React.createElement("div", null, "Journal content") };
});
vi.mock("@/pages/trading/SettingsHub", async () => {
  settingsLoad.count += 1;
  const React = await import("react");
  return {
    SettingsHub: ({ onClose }: { onClose?: () => void }) =>
      React.createElement(
        "div",
        { role: "dialog", "aria-label": "Settings" },
        React.createElement("button", { type: "button", onClick: onClose }, "Close"),
      ),
  };
});
vi.mock("@/pages/trading/ChartToolbar", () => ({
  ChartToolbar: () => null,
}));
vi.mock("@/components/ConnectionIndicator", () => ({ useIsFeedConnected: () => true }));
vi.mock("@/services/queries", () => ({
  useCandles: () => ({ data: [] }),
  useSymbols: () => ({ data: [] }),
  usePositions: () => ({ data: [] }),
  useOrders: () => ({ data: [] }),
  useJournalEntries: () => ({ data: { entries: [] }, isLoading: false }),
  useCreateJournalEntry: () => ({ mutate: vi.fn() }),
  useUpdateJournalEntry: () => ({ mutate: vi.fn() }),
  useDeleteJournalEntry: () => ({ mutate: vi.fn() }),
  useClosePosition: () => ({ mutate: vi.fn(), isPending: false }),
  useCloseAllPositions: () => ({ mutate: vi.fn(), isPending: false }),
  useCancelOrder: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/pages/trading/useReplayChartData", () => ({
  useReplayChartData: () => ({ replayCandles: [], replayTradeEvents: undefined }),
}));
vi.mock("@/pages/trading/useReplayPlayback", () => ({ useReplayPlayback: () => {} }));
vi.mock("@/hooks/useChartDrawings", () => ({
  useChartDrawings: () => ({
    drawings: [],
    addDrawing: vi.fn(),
    updateDrawing: vi.fn(),
    updateDrawings: vi.fn(),
    removeDrawing: vi.fn(),
    removeDrawings: vi.fn(),
    clearDrawings: vi.fn(),
    undo: vi.fn(),
    redo: vi.fn(),
  }),
}));
vi.mock("@/ocd/alerts", () => ({ useAlertLog: () => [], ocdBaseUrl: () => "" }));
vi.mock("@/ocd/UiBridge", () => ({ UiBridge: () => null }));
vi.mock("@/components/trading/TradingOverlays", () => ({ TradingOverlays: () => null }));
vi.mock("@/pages/trading/ChartPanel.tsx", () => ({ OPEN_CHART_SETTINGS: "oc:open-chart-settings" }));
vi.mock("@/pages/trading/ChartGrid", async () => {
  const React = await import("react");
  return {
    ChartGrid: () => React.createElement("div", { "data-testid": "chart-grid" }),
  };
});
vi.mock("@/pages/trading/BottomPanel", () => ({ BottomPanel: () => null }));
vi.mock("@/pages/trading/WatchlistPanel", () => ({ WatchlistPanel: () => null }));
vi.mock("@/pages/trading/PositionsPanel", () => ({ PositionsPanel: () => null }));
vi.mock("@/pages/trading/IndicatorLegends", () => ({ AlertDialog: () => null }));
vi.mock("@/pages/trading/OrderPanel", () => ({ OrderPanel: () => null }));
vi.mock("@/pages/trading/DOMPanel", () => ({ DOMPanel: () => null }));
vi.mock("@/pages/trading/AlertsPanel", () => ({ AlertsPanel: () => null }));
vi.mock("@/pages/trading/ReplayTransport", () => ({ ReplayTransport: () => null }));
vi.mock("@/pages/trading/MarketClosedBanner", () => ({ MarketClosedBanner: () => null }));
vi.mock("@/components/TradingPowerFeatures", () => ({ NewsFeed: () => null }));
vi.mock("@/components/TradingViewWidgets", () => ({ TradingViewTechnicalAnalysis: () => null }));
vi.mock("@/components/ui/panel-skeleton", () => ({ PanelSkeleton: () => null }));

import { settingsSync } from "@/lib/settings-sync";
import { useAuthStore } from "@/services/store";
import { TerminalProvider } from "@/terminal/context";
import { TradingPage } from "@/pages/TradingPage";

function renderPage() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <TerminalProvider>
        <TradingPage />
      </TerminalProvider>
    </QueryClientProvider>,
  );
}

async function switchMode(user: ReturnType<typeof userEvent.setup>, label: string) {
  await user.click(screen.getByRole("button", { name: /^Mode: / }));
  await user.click(within(screen.getByRole("menu", { name: "Mode" })).getByRole("menuitem", { name: label }));
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  settingsSync.setEnabled(false);
  useAuthStore.setState({ user: null });
  vi.stubEnv("VITE_OCD", "1");
  window.history.replaceState(null, "", "/");
});

afterEach(() => {
  settingsSync.setEnabled(true);
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  localStorage.clear();
  sessionStorage.clear();
  useAuthStore.setState({ user: null });
  window.history.replaceState(null, "", "/");
});

describe("workspace mode switcher (75.4, 80.1)", () => {
  it("keeps Lab, Journal and settings out of the first load until selected", async () => {
    expect(labLoad.count).toBe(0);
    expect(journalLoad.count).toBe(0);
    expect(settingsLoad.count).toBe(0);
    const user = userEvent.setup();
    renderPage();
    expect(await screen.findByRole("button", { name: "Mode: Trading" })).toBeTruthy();
    expect(labLoad.count).toBe(0);
    expect(journalLoad.count).toBe(0);
    expect(settingsLoad.count).toBe(0);
    const source = readFileSync("src/pages/TradingPage.tsx", "utf8");
    expect(source).toMatch(/lazy\(\(\)\s*=>\s*import\("\.\/trading\/LabPanel\.tsx"\)/);
    expect(source).toMatch(/lazy\(\(\)\s*=>\s*import\("\.\/trading\/OcdJournalPanel\.tsx"\)/);
    expect(source).toMatch(/lazy\(\(\)\s*=>\s*import\("\.\/trading\/SettingsHub\.tsx"\)/);

    await user.click(screen.getByRole("button", { name: "Account menu" }));
    await user.click(within(screen.getByRole("menu", { name: "Account" })).getByRole("menuitem", { name: "Account settings" }));
    expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
    expect(settingsLoad.count).toBeGreaterThan(0);
  });

  it("switches modes through the one mode menu and updates the URL hash", async () => {
    const user = userEvent.setup();
    renderPage();
    const trigger = await screen.findByRole("button", { name: "Mode: Trading" });
    await user.click(trigger);
    const menu = screen.getByRole("menu", { name: "Mode" });
    expect(within(menu).getAllByRole("menuitem")).toHaveLength(3);
    await user.click(within(menu).getByRole("menuitem", { name: "Lab" }));
    expect(await screen.findByText("Lab accounts")).toBeTruthy();
    expect(window.location.hash).toBe("#lab");
    expect(screen.getByRole("button", { name: "Mode: Lab" })).toBeTruthy();

    await switchMode(user, "Journal");
    expect(await screen.findByText("Journal content")).toBeTruthy();
    expect(window.location.hash).toBe("#journal");

    await switchMode(user, "Trading");
    await waitFor(() => expect(window.location.hash).toBe("#trading"));
    expect(screen.queryByText("Journal content")).toBeNull();
    expect(screen.getByRole("button", { name: "Mode: Trading" })).toBeTruthy();
  });

  it("opens the mode named by the URL hash", async () => {
    window.history.replaceState(null, "", "/#lab");
    const first = renderPage();
    expect(await screen.findByText("Lab accounts")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Mode: Lab" })).toBeTruthy();
    first.unmount();

    window.history.replaceState(null, "", "/#journal");
    renderPage();
    expect(await screen.findByText("Journal content")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Mode: Journal" })).toBeTruthy();
  });

  it("remembers the last mode per viewer", async () => {
    useAuthStore.setState({ user: { id: "u1" } as never });
    const user = userEvent.setup();
    const first = renderPage();
    await switchMode(user, "Lab");
    expect(await screen.findByText("Lab accounts")).toBeTruthy();
    expect(window.location.hash).toBe("#lab");
    first.unmount();

    window.history.replaceState(null, "", "/");
    const again = renderPage();
    expect(await screen.findByText("Lab accounts")).toBeTruthy();
    expect(window.location.hash).toBe("#lab");
    expect(screen.getByRole("button", { name: "Mode: Lab" })).toBeTruthy();
    again.unmount();

    useAuthStore.setState({ user: { id: "u2" } as never });
    window.history.replaceState(null, "", "/");
    renderPage();
    expect(await screen.findByRole("button", { name: "Mode: Trading" })).toBeTruthy();
    expect(screen.queryByText("Lab accounts")).toBeNull();
  });

  it("switches modes with a keyboard shortcut each", async () => {
    renderPage();
    const trading = await screen.findByRole("button", { name: "Mode: Trading" });
    expect(trading.getAttribute("aria-keyshortcuts")).toBe("Alt+1");
    fireEvent.keyDown(window, { key: "2", altKey: true });
    expect(await screen.findByText("Lab accounts")).toBeTruthy();
    expect(window.location.hash).toBe("#lab");
    expect(screen.getByRole("button", { name: "Mode: Lab" }).getAttribute("aria-keyshortcuts")).toBe("Alt+2");
    fireEvent.keyDown(window, { key: "3", altKey: true });
    expect(await screen.findByText("Journal content")).toBeTruthy();
    expect(window.location.hash).toBe("#journal");

    fireEvent.keyDown(window, { key: "4", altKey: true, code: "Digit4" });
    expect(window.location.hash).toBe("#journal");
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();

    fireEvent.keyDown(window, { key: "1", altKey: true, code: "Digit1" });
    await waitFor(() => expect(window.location.hash).toBe("#trading"));
  });

  it("ignores shortcuts while typing and survives a malformed hash", async () => {
    window.history.replaceState(null, "", "/#%E0%A4%A");
    renderPage();
    expect(await screen.findByRole("button", { name: "Mode: Trading" })).toBeTruthy();
    expect(window.location.hash).toBe("#trading");

    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    fireEvent.keyDown(input, { key: "2", altKey: true, code: "Digit2" });
    expect(screen.getByRole("button", { name: "Mode: Trading" })).toBeTruthy();
    input.remove();
  });
});

it("mounts a chart in the Lab workspace", async () => {
  window.history.replaceState(null, "", "/#lab");
  renderPage();
  expect(await screen.findByText("Lab accounts")).toBeTruthy();
  expect(await screen.findByTestId("chart-grid")).toBeTruthy();
});

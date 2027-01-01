import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/components/ConnectionIndicator", () => ({
  useIsFeedConnected: () => true,
}));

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
vi.mock("@/ocd/alerts", () => ({ useAlertLog: () => [] }));
vi.mock("@/ocd/UiBridge", () => ({ UiBridge: () => null }));
vi.mock("@/components/trading/TradingOverlays", () => ({ TradingOverlays: () => null }));
vi.mock("@/pages/trading/ChartPanel.tsx", () => ({ OPEN_CHART_SETTINGS: "oc:open-chart-settings" }));
vi.mock("@/pages/trading/ChartGrid", () => ({ ChartGrid: () => null }));
vi.mock("@/pages/trading/ChartToolbar", () => ({
  ChartToolbar: () => null,
  ChartToolbarTools: () => null,
}));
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

const originalWidth = window.innerWidth;

function setWindowWidth(width: number) {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: width });
}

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

function panel(): HTMLElement {
  return screen.getByTestId("right-panel");
}

function handle(): HTMLElement {
  return screen.getByRole("separator", { name: "Resize order panel" });
}

function width(): number {
  return Math.round(parseFloat(panel().style.width));
}

function drag(fromX: number, toX: number) {
  fireEvent.mouseDown(handle(), { clientX: fromX });
  fireEvent.mouseMove(window, { clientX: toX });
  fireEvent.mouseUp(window);
}

beforeEach(() => {
  localStorage.clear();
  settingsSync.setEnabled(false);
  useAuthStore.setState({ user: null });
  setWindowWidth(1024);
});

afterEach(() => {
  settingsSync.setEnabled(true);
  vi.restoreAllMocks();
  localStorage.clear();
  useAuthStore.setState({ user: null });
  setWindowWidth(originalWidth);
});

describe("draggable order panel width (75.1)", () => {
  it("defaults to 280 px and follows a mouse drag", () => {
    renderPage();
    expect(width()).toBe(280);
    drag(500, 400);
    expect(width()).toBe(380);
  });

  it("clamps to 260 px and to 480 px or 40% of the window", () => {
    setWindowWidth(1400);
    renderPage();
    expect(width()).toBe(320);
    drag(400, 1200);
    expect(width()).toBe(260);
    drag(1200, 0);
    expect(width()).toBe(480);

    // 1024 px window: 40% is 409 px, the smaller maximum.
    localStorage.clear();
    setWindowWidth(1024);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <TerminalProvider>
          <TradingPage />
        </TerminalProvider>
      </QueryClientProvider>,
    );
    const handles = screen.getAllByRole("separator", { name: "Resize order panel" });
    const last = handles[handles.length - 1]!;
    fireEvent.mouseDown(last, { clientX: 1200 });
    fireEvent.mouseMove(window, { clientX: 0 });
    fireEvent.mouseUp(window);
    const panels = screen.getAllByTestId("right-panel");
    expect(Math.round(parseFloat(panels[panels.length - 1]!.style.width))).toBe(409);
  });

  it("resizes with keyboard arrows and Home/End", () => {
    setWindowWidth(1400);
    renderPage();
    expect(width()).toBe(320);
    fireEvent.keyDown(handle(), { key: "ArrowRight" });
    expect(width()).toBe(304);
    fireEvent.keyDown(handle(), { key: "ArrowLeft" });
    expect(width()).toBe(320);
    fireEvent.keyDown(handle(), { key: "Home" });
    expect(width()).toBe(260);
    fireEvent.keyDown(handle(), { key: "End" });
    expect(width()).toBe(480);
  });

  it("resizes on touch", () => {
    renderPage();
    fireEvent.touchStart(handle(), { touches: [{ clientX: 500 }] });
    fireEvent.touchMove(window, { touches: [{ clientX: 450 }] });
    fireEvent.touchEnd(window);
    expect(width()).toBe(330);
  });

  it("double click restores the default and xl keeps 320 px", () => {
    const first = renderPage();
    drag(500, 400);
    expect(width()).toBe(380);
    fireEvent.doubleClick(handle());
    expect(width()).toBe(280);
    first.unmount();
    localStorage.clear();

    setWindowWidth(1400);
    renderPage();
    const handles = screen.getAllByRole("separator", { name: "Resize order panel" });
    const last = handles[handles.length - 1]!;
    fireEvent.mouseDown(last, { clientX: 500 });
    fireEvent.mouseMove(window, { clientX: 400 });
    fireEvent.mouseUp(window);
    const panels = screen.getAllByTestId("right-panel");
    expect(Math.round(parseFloat(panels[panels.length - 1]!.style.width))).toBe(420);
    fireEvent.doubleClick(last);
    expect(Math.round(parseFloat(panels[panels.length - 1]!.style.width))).toBe(320);
  });

  it("remembers the width per viewer across a reload", () => {
    useAuthStore.setState({ user: { id: "u1" } as never });
    const first = renderPage();
    drag(500, 400);
    expect(width()).toBe(380);
    first.unmount();

    const again = renderPage();
    expect(width()).toBe(380);
    again.unmount();

    useAuthStore.setState({ user: { id: "u2" } as never });
    const other = renderPage();
    expect(width()).toBe(280);
    drag(500, 430);
    expect(width()).toBe(350);
    other.unmount();

    useAuthStore.setState({ user: { id: "u1" } as never });
    renderPage();
    expect(width()).toBe(380);
  });
});

import { act, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const feed = vi.hoisted(() => ({ connected: true }));

vi.mock("@/components/ConnectionIndicator", () => ({
  useIsFeedConnected: () => feed.connected,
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

vi.mock("@/pages/trading/useReplayPlayback", () => ({
  useReplayPlayback: () => {},
}));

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
vi.mock("@/components/TradingViewWidgets", () => ({
  TradingViewTechnicalAnalysis: () => null,
}));
vi.mock("@/components/ui/panel-skeleton", () => ({ PanelSkeleton: () => null }));

import { settingsSync } from "@/lib/settings-sync";
import { api } from "@/services/api";
import { useTradingStore } from "@/services/store";
import { toast } from "@/services/toast";
import { TerminalProvider } from "@/terminal/context";
import { useTerminal, type TerminalContextValue } from "@/terminal/use-terminal";
import type { PlaceOrderInput } from "@/services/schemas";
import { TradingPage } from "@/pages/TradingPage";

function orderInput(accountId: string): PlaceOrderInput {
  return { accountId, symbol: "EURUSD", side: "BUY", type: "MARKET", quantity: 1 };
}

function renderContext() {
  let terminal!: TerminalContextValue;
  function Probe() {
    terminal = useTerminal();
    return null;
  }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <TerminalProvider>
        <Probe />
      </TerminalProvider>
    </QueryClientProvider>,
  );
  return () => terminal;
}

let toasts: Array<{ title: string; message: string }> = [];
let stopToasts: (() => void) | undefined;

beforeEach(() => {
  localStorage.clear();
  settingsSync.setEnabled(false);
  feed.connected = true;
  toasts = [];
  stopToasts = toast.subscribe((entry) => toasts.push(entry));
  useTradingStore.setState({
    activeAccountId: null,
    accounts: [],
    positions: [],
    orders: [],
    isReplaying: false,
    replayVersion: 0,
  });
});

afterEach(() => {
  stopToasts?.();
  stopToasts = undefined;
  settingsSync.setEnabled(true);
  useTradingStore.setState({ activeAccountId: null, isReplaying: false });
  vi.restoreAllMocks();
  localStorage.clear();
});

describe("terminal order readiness guards", () => {
  it("refuses a direct order while the feed is disconnected", async () => {
    feed.connected = false;
    useTradingStore.setState({ activeAccountId: "acc1" });
    const placeOrder = vi.spyOn(api, "placeOrder").mockResolvedValue({ id: "o1" } as never);
    const terminal = renderContext();

    await act(async () => {
      await expect(terminal().submitOrderDirect(orderInput("acc1"))).rejects.toThrow();
    });
    expect(placeOrder).not.toHaveBeenCalled();
    expect(toasts.some((entry) => /No Data Feed/i.test(entry.title))).toBe(true);
  });

  it("refuses a direct order without an account or for another account", async () => {
    useTradingStore.setState({ activeAccountId: null });
    const placeOrder = vi.spyOn(api, "placeOrder").mockResolvedValue({ id: "o1" } as never);
    const terminal = renderContext();

    await act(async () => {
      await expect(terminal().submitOrderDirect(orderInput("acc1"))).rejects.toThrow();
    });
    expect(placeOrder).not.toHaveBeenCalled();

    act(() => useTradingStore.setState({ activeAccountId: "acc1" }));
    await act(async () => {
      await expect(terminal().submitOrderDirect(orderInput("acc2"))).rejects.toThrow();
    });
    expect(placeOrder).not.toHaveBeenCalled();
  });

  it("does not open the chart context confirmation while the feed is down", () => {
    feed.connected = false;
    useTradingStore.setState({ activeAccountId: "acc1" });
    const terminal = renderContext();

    act(() => terminal().quickOrder("BUY", "LIMIT", 1.1));
    expect(screen.queryByText(/Confirm BUY Order/i)).not.toBeInTheDocument();
    expect(toasts.some((entry) => /No Data Feed/i.test(entry.title))).toBe(true);
  });
});

describe("mobile order entry", () => {
  function renderPage() {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <TerminalProvider>
          <TradingPage />
        </TerminalProvider>
      </QueryClientProvider>,
    );
  }

  it("refuses a mobile order without an active account instead of sending undefined", async () => {
    renderPage();
    fireEvent.click(screen.getByText("$"));
    fireEvent.click(await screen.findByRole("button", { name: /BUY/ }));

    expect(screen.queryByText(/Confirm BUY Order/i)).not.toBeInTheDocument();
    expect(toasts.some((entry) => /No Account/i.test(entry.title))).toBe(true);
  });

  it("still opens confirmation when an account is active", async () => {
    useTradingStore.setState({ activeAccountId: "acc1" });
    renderPage();
    fireEvent.click(screen.getByText("$"));
    fireEvent.click(await screen.findByRole("button", { name: /BUY/ }));

    expect(await screen.findByText(/Confirm BUY Order/i)).toBeInTheDocument();
  });
});

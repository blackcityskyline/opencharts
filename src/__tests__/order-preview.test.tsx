import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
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

import { DOMPanel } from "@/pages/trading/DOMPanel";
import { TradeHotkeys } from "@/components/trading/TradeHotkeys";
import { dispatchKey, resetCommands } from "@/lib/commands";
import { writeTradingPrefs } from "@/lib/trading-prefs";
import type { TradingState } from "@/lib/trading-store";
import { api } from "@/services/api";
import { useTradingStore } from "@/services/store";
import { settingsSync } from "@/lib/settings-sync";
import { TerminalContext } from "@/terminal/use-terminal";
import { TerminalProvider } from "@/terminal/context";
import { useTerminal, type TerminalContextValue } from "@/terminal/use-terminal";

const TICK = { bid: 1.1, ask: 1.1002, timestamp: 1 };

function fakeStore(state: TradingState) {
  return {
    getState: () => state,
    subscribe: () => () => undefined,
    resync: vi.fn(async () => undefined),
  };
}

const PAPER = {
  id: "paper",
  label: "Paper",
  platform: "paper",
  mode: "demo",
  groupName: "",
  tags: [],
  tradingEnabled: true,
};
const LIVE = { ...PAPER, id: "live", label: "Live", platform: "oanda", mode: "live" };

function state(overrides: Partial<TradingState> = {}): TradingState {
  return {
    accounts: [PAPER],
    selected: ["paper"],
    positions: {},
    orders: {},
    balances: {},
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
    ...overrides,
  };
}

function position(accountId = "live") {
  return {
    id: "p1",
    accountId,
    symbol: "EURUSD",
    side: "long",
    lots: 1,
    entry: 1.1,
    stop: 1.09,
    take: null,
    openedAt: 0,
    confirmed: true,
  };
}

describe("61.15 order preview from clicks", () => {
  beforeEach(() => {
    settingsSync.setEnabled(false);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    localStorage.clear();
    resetCommands();
    settingsSync.setEnabled(true);
  });

  it("opens a preview on depth/ladder price clicks and keeps instant mode off by default", () => {
    const previewPriceOrder = vi.fn();
    const instantPriceOrder = vi.fn();
    const context = {
      previewPriceOrder,
      instantPriceOrder,
    } as unknown as TerminalContextValue;
    const view = render(
      <TerminalContext.Provider value={context}>
        <DOMPanel symbol="EURUSD" tick={TICK} />
      </TerminalContext.Provider>,
    );

    const switchControl = screen.getByLabelText("Instant ladder orders") as HTMLInputElement;
    expect(switchControl.checked).toBe(false);
    const priceCells = view.container.querySelectorAll("[data-ladder-price]");
    expect(priceCells.length).toBeGreaterThan(0);

    fireEvent.click(priceCells[0]!);
    expect(previewPriceOrder).toHaveBeenCalledTimes(1);
    expect(instantPriceOrder).not.toHaveBeenCalled();

    fireEvent.click(switchControl);
    expect(switchControl.checked).toBe(true);
    fireEvent.click(priceCells[0]!);
    expect(instantPriceOrder).toHaveBeenCalledTimes(1);
  });

  it("records in the journal that a confirmed chart order was sent after Confirm", async () => {
    const placeOrder = vi.spyOn(api, "placeOrder").mockResolvedValue({ id: "o1" } as never);
    const createJournalEntry = vi
      .spyOn(api, "createJournalEntry")
      .mockResolvedValue({ id: "j1" } as never);
    localStorage.clear();
    feed.connected = true;
    useTradingStore.setState({
      activeAccountId: "acc1",
      accounts: [
        {
          id: "acc1",
          label: "Paper",
          platform: "paper",
          mode: "demo",
          groupName: "",
          tags: [],
          tradingEnabled: true,
        } as never,
      ],
      positions: [],
      orders: [],
      isReplaying: false,
      replayVersion: 0,
    });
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

    act(() => terminal.quickOrder("BUY", "LIMIT", 1.1));
    expect(placeOrder).not.toHaveBeenCalled();
    expect(await screen.findByText(/Confirm BUY Order/i)).toBeInTheDocument();
    expect(placeOrder).not.toHaveBeenCalled();
    expect(createJournalEntry).not.toHaveBeenCalled();
    const confirm = screen.getAllByRole("button", { name: /Confirm BUY/i }).at(-1)!;
    fireEvent.click(confirm);
    await waitFor(() => expect(placeOrder).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(createJournalEntry).toHaveBeenCalledWith(
        expect.objectContaining({ notes: expect.stringMatching(/confirm/i) }),
      ),
    );
  });

  it("opens a preview for hotkeys on a non-paper account but keeps paper immediate", async () => {
    const calls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string, init: RequestInit = {}) => {
        calls.push(`${init.method ?? "GET"} ${input}`);
        return new Response(JSON.stringify({ ok: true }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }),
    );
    writeTradingPrefs({ enabled: true, confirm: true });
    const live = fakeStore(
      state({
        accounts: [LIVE],
        selected: ["live"],
        positions: { live: [position("live")] },
      }),
    );
    const view = render(<TradeHotkeys symbol="EURUSD" store={live} />);
    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "c" }));
    });
    await act(async () => undefined);
    expect(calls).toEqual([]);
    expect(await screen.findByRole("button", { name: "Confirm" })).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    });
    await act(async () => undefined);
    expect(calls).toHaveLength(1);
    view.unmount();

    calls.length = 0;
    const paper = fakeStore(
      state({
        accounts: [PAPER],
        selected: ["paper"],
        positions: { paper: [position("paper")] },
      }),
    );
    render(<TradeHotkeys symbol="EURUSD" store={paper} />);
    await act(async () => {
      dispatchKey(new KeyboardEvent("keydown", { key: "c" }));
    });
    await act(async () => undefined);
    expect(calls).toHaveLength(1);
  });
});

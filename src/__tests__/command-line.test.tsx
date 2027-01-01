import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CommandHost } from "@/components/CommandHost.tsx";
import { SearchLauncher } from "@/pages/trading/SearchLauncher.tsx";
import { __resetCommandDispatcherForTests, resetCommands } from "@/lib/commands.ts";
import { loadWatchlistFavorites, WATCHLIST_KEY } from "@/pages/trading/watchlist-favorites.ts";
import { safeStorage } from "@/lib/safe-storage.ts";
import { TerminalContext, type TerminalContextValue } from "@/terminal/use-terminal.ts";
import { useTradingStore } from "@/services/store.tsx";

const OPEN_CHART_SETTINGS = "oc:open-chart-settings";

function symbol(name: string) {
  return {
    id: name,
    name,
    displayName: name,
    category: "FOREX",
    contractSize: 100_000,
    tickSize: 0.0001,
    tickValue: 1,
    marginPercent: 2,
    maxLeverage: 50,
    commission: 0,
    swapLong: 0,
    swapShort: 0,
    tradingHoursStart: null,
    tradingHoursEnd: null,
    isActive: true,
    source: "oanda",
    market: "fx",
  };
}

beforeEach(() => {
  localStorage.clear();
  resetCommands();
  __resetCommandDispatcherForTests();
  useTradingStore.setState({
    symbols: [symbol("EURUSD"), symbol("GBPUSD")],
    selectedSymbol: "EURUSD",
    ticks: {},
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  resetCommands();
  __resetCommandDispatcherForTests();
  localStorage.clear();
});

async function openPalette() {
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  return (await screen.findByLabelText("Search markets")) as HTMLInputElement;
}

describe("61.12 command line search through the 80.2 launcher", () => {
  it("changes symbol from the keyboard only", async () => {
    render(<SearchLauncher />);
    const input = await openPalette();
    await userEvent.type(input, "gbpusd");
    expect(await screen.findByRole("option", { name: /GBPUSD/ })).toBeInTheDocument();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useTradingStore.getState().selectedSymbol).toBe("GBPUSD");
  });

  it("adds an indicator from the keyboard only", async () => {
    const addIndicator = vi.fn();
    const terminal = { addIndicator } as unknown as TerminalContextValue;
    render(
      <TerminalContext.Provider value={terminal}>
        <SearchLauncher />
      </TerminalContext.Provider>,
    );
    const input = await openPalette();
    await userEvent.type(input, "rsi");
    expect(await screen.findByRole("option", { name: /Relative Strength Index/i })).toBeInTheDocument();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(addIndicator).toHaveBeenCalledWith("RSI");
  });

  it("opens settings from the keyboard only", async () => {
    const listener = vi.fn();
    window.addEventListener(OPEN_CHART_SETTINGS, listener);
    try {
      render(<SearchLauncher />);
      const input = await openPalette();
      await userEvent.type(input, "trading");
      expect(await screen.findByRole("option", { name: /Settings: Trading/i })).toBeInTheDocument();
      fireEvent.keyDown(input, { key: "Enter" });
      expect(listener).toHaveBeenCalledTimes(1);
      expect((listener.mock.calls[0]![0] as CustomEvent).detail).toBe("trading");
    } finally {
      window.removeEventListener(OPEN_CHART_SETTINGS, listener);
    }
  });

  it("opens on typing on the chart but never from an order field", async () => {
    render(
      <>
        <SearchLauncher />
        <input aria-label="Order quantity" data-order-form />
      </>,
    );
    const orderInput = screen.getByLabelText("Order quantity");
    fireEvent.keyDown(orderInput, { key: "e" });
    expect(screen.queryByLabelText("Search markets")).toBeNull();

    fireEvent.keyDown(document.body, { key: "e" });
    const input = (await screen.findByLabelText("Search markets")) as HTMLInputElement;
    expect(input.value).toBe("e");
  });

  it("Ctrl+K also stays out of order fields", () => {
    render(
      <>
        <SearchLauncher />
        <input aria-label="Order quantity" data-order-form />
      </>,
    );
    fireEvent.keyDown(screen.getByLabelText("Order quantity"), {
      key: "k",
      ctrlKey: true,
    });
    expect(screen.queryByLabelText("Search markets")).toBeNull();
  });

  it("Alt+W adds the current symbol to the active watchlist", async () => {
    safeStorage.removeItem(WATCHLIST_KEY);
    render(<CommandHost />);
    await waitFor(() => expect(screen.queryByLabelText("Search markets")).toBeNull());
    await act(async () => {
      fireEvent.keyDown(window, { key: "w", altKey: true });
    });
    expect(loadWatchlistFavorites()).toContain("EURUSD");
  });
});

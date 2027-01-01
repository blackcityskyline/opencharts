import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SearchLauncher } from "../pages/trading/SearchLauncher.tsx";
import { registerCommand, resetCommands } from "../lib/commands.ts";
import { loadWatchlistFavorites } from "../pages/trading/watchlist-favorites.ts";
import { useTradingStore } from "../services/store.tsx";

const SYMBOLS = [
  {
    id: "EURUSD",
    name: "EURUSD",
    displayName: "Euro / Dollar",
    category: "FOREX",
    source: "oanda",
    market: "fx",
  },
  {
    id: "GBPUSD",
    name: "GBPUSD",
    displayName: "Pound / Dollar",
    category: "FOREX",
    source: "oanda",
    market: "fx",
  },
  {
    id: "XAUUSD",
    name: "XAUUSD",
    displayName: "Gold",
    category: "METALS",
    source: "oanda",
    market: "fx",
  },
  {
    id: "BTCUSD",
    name: "BTCUSD",
    displayName: "Bitcoin",
    category: "CRYPTO",
    source: "oanda",
    market: "fx",
  },
  {
    id: "bybit:ETHUSDT.P",
    name: "bybit:ETHUSDT.P",
    displayName: "ETH/USDT",
    category: "CRYPTO",
    source: "bybit",
    market: "perp",
  },
  {
    id: "binance:ETHUSDT",
    name: "binance:ETHUSDT",
    displayName: "ETH/USDT",
    category: "CRYPTO",
    source: "binance",
    market: "spot",
  },
  {
    id: "SPX500",
    name: "SPX500",
    displayName: "S&P 500",
    category: "INDICES",
    source: "oanda",
    market: "fx",
  },
  {
    id: "AAPL",
    name: "AAPL",
    displayName: "Apple",
    category: "STOCKS",
    source: "oanda",
    market: "fx",
  },
].map((row) => ({
  ...row,
  contractSize: 1,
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
}));

const NOW = 1_800_000_000;

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function stubServer(options: { calendar?: boolean } = {}) {
  const fetchMock = vi.fn(async (input: string | URL | Request) => {
    const url = new URL(
      typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url,
      "http://ocd.test",
    );
    if (url.pathname === "/api/quotes") {
      const wanted = (url.searchParams.get("symbols") ?? "").split(",");
      const prices: Record<string, [number, number]> = {
        EURUSD: [1.1, 1.1002],
        XAUUSD: [2400, 2400.4],
        BTCUSD: [65000, 65010],
        AAPL: [190, 190.2],
        SPX500: [5200, 5201],
        "bybit:ETHUSDT.P": [3200, 3200.5],
        "binance:ETHUSDT": [3200, 3200.4],
      };
      return json(
        wanted
          .filter((symbol) => prices[symbol])
          .map((symbol) => ({
            symbol,
            bid: prices[symbol]![0],
            ask: prices[symbol]![1],
            ts: NOW,
          })),
      );
    }
    if (url.pathname === "/api/archive/candles") {
      const symbol = url.searchParams.get("symbol") ?? "";
      if (symbol === "GBPUSD") return new Response(null, { status: 404 });
      const closes: Record<string, number[]> = {
        EURUSD: [1.08, 1.09, 1.1],
        XAUUSD: [2350, 2380, 2400],
        BTCUSD: [64000, 64500, 65000],
        AAPL: [185, 188, 190],
        SPX500: [5100, 5150, 5200],
        "bybit:ETHUSDT.P": [3100, 3150, 3200],
        "binance:ETHUSDT": [3100, 3150, 3200],
      };
      return json(
        (closes[symbol] ?? []).map((close, index) => ({
          time: NOW - (closes[symbol]!.length - index) * 86400,
          open: close,
          high: close,
          low: close,
          close,
          volume: 1,
        })),
      );
    }
    if (url.pathname === "/api/archive/status") {
      return json({
        dbBytes: 1024,
        symbols: [
          {
            symbol: "EURUSD",
            days: 30,
            from: NOW - 30 * 86400,
            to: NOW,
            gaps: 0,
            rows: 100,
            reason: null,
            running: false,
            checked: 0,
            mismatches: 0,
            lastCheck: null,
          },
        ],
      });
    }
    if (url.pathname === "/api/calendar") {
      return json({
        events:
          options.calendar === false
            ? []
            : [
                {
                  id: "cpi",
                  ts: NOW,
                  tsKind: "time",
                  currency: "USD",
                  title: "CPI",
                  impact: "high",
                  forecast: "2.5%",
                  previous: "2.7%",
                  actual: "",
                  source: "week",
                },
              ],
      });
    }
    return new Response(null, { status: 404 });
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

beforeEach(() => {
  localStorage.clear();
  resetCommands();
  useTradingStore.setState({
    symbols: SYMBOLS as never,
    selectedSymbol: "EURUSD",
    ticks: {},
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  resetCommands();
  localStorage.clear();
});

async function openLauncher() {
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  return screen.findByRole("dialog", { name: "Search launcher" });
}

describe("80.2 search launcher", () => {
  it("shows only categories with data and filters the asset list", async () => {
    stubServer();
    render(<SearchLauncher chartSymbols={["EURUSD", "BTCUSD"]} />);
    await openLauncher();

    await screen.findByRole("tab", { name: "Economy" });
    const tabs = within(screen.getByRole("tablist"))
      .getAllByRole("tab")
      .map((tab) => tab.textContent?.trim());
    expect(tabs).toContain("All");
    expect(tabs).toContain("Equities");
    expect(tabs).toContain("Crypto");
    expect(tabs).toContain("Forex");
    expect(tabs).toContain("Commodities");
    expect(tabs).toContain("Indices");
    expect(tabs).not.toContain("Futures");
    expect(tabs).not.toContain("Bonds");

    const assets = () => screen.getByRole("region", { name: "Assets" });
    fireEvent.click(screen.getByRole("tab", { name: "Crypto" }));
    expect(within(assets()).queryByText("EURUSD")).toBeNull();
    expect(within(assets()).getByText("BTCUSD")).toBeTruthy();
    expect(within(assets()).getByText("ETHUSDT")).toBeTruthy();

    const browse = screen.getByRole("region", { name: "Browse" });
    fireEvent.click(within(browse).getByRole("checkbox", { name: "Bybit" }));
    expect(within(assets()).getByText("ETHUSDT")).toBeTruthy();
    expect(within(assets()).queryByText("BTCUSD")).toBeNull();

    fireEvent.click(within(browse).getByRole("checkbox", { name: "Bybit" }));
    fireEvent.click(screen.getByRole("tab", { name: "All" }));
    fireEvent.click(within(browse).getByRole("checkbox", { name: "Stocks" }));
    expect(within(assets()).getByText("AAPL")).toBeTruthy();
    expect(within(assets()).queryByText("BTCUSD")).toBeNull();
  });

  it("omits the Economy tab when the calendar has no data", async () => {
    stubServer({ calendar: false });
    render(<SearchLauncher />);
    await openLauncher();
    await waitFor(() => expect(screen.queryByRole("tab", { name: "Economy" })).toBeNull());
    expect(screen.queryByRole("tab", { name: "Futures" })).toBeNull();
  });

  it("lists every variant of the highlighted instrument and lets a variant be picked", async () => {
    stubServer();
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, "eth");

    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByRole("button", { name: /Bybit Perp/ })).toBeTruthy();
    expect(within(details).getByRole("button", { name: /Binance Spot/ })).toBeTruthy();

    fireEvent.click(within(details).getByRole("button", { name: /Bybit Perp/ }));
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useTradingStore.getState().selectedSymbol).toBe("bybit:ETHUSDT.P");
    expect(JSON.parse(localStorage.getItem("oc_recent_symbols") ?? "[]")).toContain(
      "bybit:ETHUSDT.P",
    );
  });

  it("shows a dash for missing price and change and provider data when known", async () => {
    stubServer();
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, "gbp");
    await waitFor(() => expect(screen.getByRole("option", { name: /GBPUSD/ })).toBeTruthy());
    const row = screen.getByRole("option", { name: /GBPUSD/ });
    expect(within(row).getAllByText("—").length).toBeGreaterThanOrEqual(2);

    await userEvent.clear(input);
    await userEvent.type(input, "eur");
    const details = await screen.findByRole("region", { name: "Details" });
    expect(await within(details).findByText(/30d history/)).toBeTruthy();
    expect(within(details).getByText(/Live/)).toBeTruthy();
  });

  it("navigates by keyboard and opens with Enter and closes with Esc", async () => {
    stubServer();
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, "usd");
    await waitFor(() => expect(screen.getAllByRole("option").length).toBeGreaterThan(1));
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useTradingStore.getState().selectedSymbol).not.toBe("EURUSD");
    expect(screen.queryByRole("dialog", { name: "Search launcher" })).toBeNull();

    const again = await openLauncher();
    fireEvent.keyDown(within(again).getByLabelText("Search markets"), { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Search launcher" })).toBeNull();
  });

  it("opens from Ctrl+K and from the open-search event, and shows recents first", async () => {
    stubServer();
    render(<SearchLauncher />);
    await openLauncher();
    const input = screen.getByLabelText("Search markets");
    await userEvent.type(input, "xau");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useTradingStore.getState().selectedSymbol).toBe("XAUUSD");

    window.dispatchEvent(new Event("oc:open-search"));
    await screen.findByRole("dialog", { name: "Search launcher" });
    const assets = screen.getByRole("region", { name: "Assets" });
    await waitFor(() =>
      expect(within(assets).getAllByRole("option")[0]?.textContent).toContain("XAUUSD"),
    );
  });

  it("lists commands with > and when nothing matches an instrument", async () => {
    stubServer();
    const run = vi.fn();
    registerCommand({ id: "test.journal", title: "Open the journal", run });
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, ">journ");
    await waitFor(() => expect(screen.getByRole("option", { name: /Open the journal/ })).toBeTruthy());
    fireEvent.keyDown(input, { key: "Enter" });
    expect(run).toHaveBeenCalledTimes(1);

    const again = await openLauncher();
    await userEvent.type(within(again).getByLabelText("Search markets"), "journ");
    await waitFor(() => expect(screen.getByRole("option", { name: /Open the journal/ })).toBeTruthy());
  });

  it("turns A/B into a compare", async () => {
    stubServer();
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, "EURUSD/XAUUSD");
    const compare = await screen.findByRole("option", { name: /Compare EURUSD vs XAUUSD/ });
    expect(compare).toBeTruthy();
    const seen: string[] = [];
    const listener = (event: Event) => seen.push((event as CustomEvent<string>).detail);
    window.addEventListener("oc-compare-symbol", listener);
    try {
      fireEvent.keyDown(input, { key: "Enter" });
      expect(seen).toEqual(["XAUUSD"]);
      expect(useTradingStore.getState().selectedSymbol).toBe("EURUSD");
    } finally {
      window.removeEventListener("oc-compare-symbol", listener);
    }
  });

  it("compares and adds to watchlist from the details column", async () => {
    stubServer();
    render(<SearchLauncher />);
    const dialog = await openLauncher();
    const input = within(dialog).getByLabelText("Search markets");
    await userEvent.type(input, "btc");
    const details = await screen.findByRole("region", { name: "Details" });
    const seen: string[] = [];
    const listener = (event: Event) => seen.push((event as CustomEvent<string>).detail);
    window.addEventListener("oc-compare-symbol", listener);
    try {
      fireEvent.click(await within(details).findByRole("button", { name: "Compare" }));
      expect(seen).toEqual(["BTCUSD"]);
    } finally {
      window.removeEventListener("oc-compare-symbol", listener);
    }
    fireEvent.click(within(details).getByRole("button", { name: /Add .*watchlist|Add to watchlist/ }));
    expect(loadWatchlistFavorites()).toContain("BTCUSD");
  });
});

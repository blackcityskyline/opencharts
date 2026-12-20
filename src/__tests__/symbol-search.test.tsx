import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SymbolSearchDialog } from "../pages/trading/SymbolSearchDialog.tsx";
import {
  filterSymbols,
  isFormulaSymbol,
  venueLabel,
} from "../pages/trading/symbol-search.ts";

const SYMBOLS = [
  { name: "EUR_USD", displayName: "Euro / Dollar", category: "FOREX" },
  { name: "XAU_USD", displayName: "Gold", category: "METALS" },
  { name: "BTC_USD", displayName: "Bitcoin", category: "CRYPTO" },
  {
    name: "bybit:ETHUSDT.P",
    displayName: "ETH/USDT",
    category: "CRYPTO",
    source: "bybit",
    market: "perp",
  },
  {
    name: "binance:ETHUSDT",
    displayName: "ETH/USDT",
    category: "CRYPTO",
    source: "binance",
    market: "spot",
  },
  { name: "SPX500_USD", displayName: "S&P 500", category: "INDICES" },
  { name: "USB10Y_USD", displayName: "US 10Y", category: "BONDS" },
  { name: "AAPL", displayName: "Apple", category: "STOCKS" },
  { name: "ALPHA(EUR_USD)", displayName: "Alpha spread", category: "FORMULA" },
];

const names = (tab: Parameters<typeof filterSymbols>[1], query = "") =>
  filterSymbols(SYMBOLS, tab, query).map((s) => s.name);

describe("symbol search categories", () => {
  it("maps each tab onto the feed's category strings", () => {
    expect(names("currencies")).toEqual(["EUR_USD"]);
    expect(names("commodities")).toEqual(["XAU_USD"]);
    expect(names("crypto")).toEqual(["BTC_USD", "bybit:ETHUSDT.P", "binance:ETHUSDT"]);
    expect(names("indices")).toEqual(["SPX500_USD"]);
    expect(names("bonds")).toEqual(["USB10Y_USD"]);
    expect(names("equities")).toEqual(["AAPL"]);
    expect(names("funds")).toEqual([]);
    expect(names("formulas")).toEqual(["ALPHA(EUR_USD)"]);
    expect(names("all")).toHaveLength(SYMBOLS.length);
  });

  it("searches inside the active tab", () => {
    expect(names("all", "gold")).toEqual(["XAU_USD"]);
    expect(names("commodities", "gold")).toEqual(["XAU_USD"]);
    expect(names("currencies", "gold")).toEqual([]);
  });

  it("labels a crypto row with its venue and market", () => {
    expect(venueLabel({ name: "bybit:ETHUSDT.P", source: "bybit", market: "perp" })).toBe(
      "Bybit · Perp",
    );
    expect(venueLabel({ name: "EURUSD", source: "oanda", market: "fx" })).toBe("OANDA · FX");
    expect(venueLabel({ name: "XAU_USD", category: "METALS" })).toBe("");
    // The venue label is searchable too: two rows can share a ticker.
    expect(names("crypto", "bybit")).toEqual(["bybit:ETHUSDT.P"]);
  });

  it("recognises formula-style symbols", () => {
    expect(isFormulaSymbol({ name: "ALPHA(EUR_USD)" })).toBe(true);
    expect(isFormulaSymbol({ name: "EUR_USD" })).toBe(false);
  });
});

describe("symbol picker panel", () => {
  it("switches the list with the tabs and selects a row", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    render(
      <SymbolSearchDialog
        open
        symbols={SYMBOLS}
        selectedSymbol="EUR_USD"
        onSelect={onSelect}
        onClose={onClose}
      />,
    );

    const tabs = screen.getByRole("tablist");
    expect(within(tabs).getAllByRole("tab")).toHaveLength(9);

    fireEvent.click(within(tabs).getByRole("tab", { name: "Crypto" }));
    expect(screen.getByText("BTC_USD")).toBeTruthy();
    expect(screen.queryByText("EUR_USD")).toBeNull();
    // The crypto rows show the venue, not just the category.
    expect(screen.getByText("Bybit · Perp")).toBeTruthy();
    expect(screen.getByText("Binance · Spot")).toBeTruthy();

    fireEvent.change(screen.getByPlaceholderText("Search symbols..."), {
      target: { value: "btc" },
    });
    fireEvent.click(screen.getByText("BTC_USD"));

    expect(onSelect).toHaveBeenCalledWith("BTC_USD");
    expect(onClose).toHaveBeenCalled();
  });

  it("closes on Escape", () => {
    const onClose = vi.fn();
    render(
      <SymbolSearchDialog
        open
        symbols={SYMBOLS}
        selectedSymbol="EUR_USD"
        onSelect={() => undefined}
        onClose={onClose}
      />,
    );
    fireEvent.keyDown(screen.getByPlaceholderText("Search symbols..."), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("closes on Escape after focus leaves the search box", () => {
    const onClose = vi.fn();
    render(
      <SymbolSearchDialog
        open
        symbols={SYMBOLS}
        selectedSymbol="EUR_USD"
        onSelect={() => undefined}
        onClose={onClose}
      />,
    );
    const tab = within(screen.getByRole("tablist")).getByRole("tab", { name: "Crypto" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SymbolSearchDialog } from "../pages/trading/SymbolSearchDialog.tsx";
import { filterSymbols, isFormulaSymbol } from "../pages/trading/symbol-search.ts";

const SYMBOLS = [
  { name: "EUR_USD", displayName: "Euro / Dollar", category: "FOREX" },
  { name: "XAU_USD", displayName: "Gold", category: "METALS" },
  { name: "BTC_USD", displayName: "Bitcoin", category: "CRYPTO" },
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
    expect(names("crypto")).toEqual(["BTC_USD"]);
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
});

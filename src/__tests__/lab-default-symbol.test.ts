import { describe, expect, it } from "vitest";
import { defaultLabSymbol, preferredLabSymbol } from "../lib/default-symbol.ts";

type Candidate = { name: string; category?: string | null; market?: string | null };

const sym = (name: string, category: string, market?: string): Candidate => ({
  name,
  category,
  market,
});

describe("80.5 lab default symbol", () => {
  it("prefers EURUSD from the connected sources", () => {
    const symbols = [
      sym("0001.HK", "STOCKS"),
      sym("BTCUSD", "CRYPTO"),
      sym("EURUSD", "FOREX", "fx"),
      sym("GBPUSD", "FOREX", "fx"),
    ];
    expect(preferredLabSymbol(symbols)?.name).toBe("EURUSD");
    expect(defaultLabSymbol(symbols)).toBe("EURUSD");
  });

  it("falls back to the first forex, then the first crypto", () => {
    expect(
      defaultLabSymbol([
        sym("0001.HK", "STOCKS"),
        sym("XAUUSD", "METALS"),
        sym("USDJPY", "FOREX"),
        sym("EURUSD", "CRYPTO"),
      ]),
    ).toBe("USDJPY");
    expect(
      defaultLabSymbol([
        sym("0001.HK", "STOCKS"),
        sym("XAUUSD", "METALS"),
        sym("BTCUSD", "CRYPTO"),
        sym("ETHUSD", "Crypto"),
      ]),
    ).toBe("BTCUSD");
  });

  it("recognises case variants and market markers", () => {
    expect(defaultLabSymbol([sym("xyz:EUR", "Forex")])).toBe("xyz:EUR");
    expect(defaultLabSymbol([sym("BTC", "Crypto")])).toBe("BTC");
    expect(defaultLabSymbol([sym("EURUSD", "Other", "fx")])).toBe("EURUSD");
  });

  it("never falls back to an arbitrary instrument", () => {
    expect(defaultLabSymbol([sym("0001.HK", "STOCKS"), sym("AAPL", "EQUITIES")])).toBeNull();
    expect(defaultLabSymbol([])).toBeNull();
  });
});

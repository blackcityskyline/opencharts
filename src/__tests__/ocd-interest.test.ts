import { describe, expect, it } from "vitest";

import { interestSymbols } from "../ocd/interest.ts";

/** docs/ROADMAP.md → 26.3: the terminal asks for what it shows, no more. */
describe("symbol interest", () => {
  it("is the chart symbol plus the watchlist, once each", () => {
    expect(interestSymbols("EURUSD", [])).toEqual(["EURUSD"]);
    expect(interestSymbols("EURUSD", ["XAUUSD", "EURUSD", "bybit:ETHUSDT.P"])).toEqual([
      "EURUSD",
      "XAUUSD",
      "bybit:ETHUSDT.P",
    ]);
  });

  it("never sends an empty entry", () => {
    expect(interestSymbols("", ["XAUUSD"])).toEqual(["XAUUSD"]);
    expect(interestSymbols("", [])).toEqual([]);
  });
});

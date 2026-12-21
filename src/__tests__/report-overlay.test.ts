import { describe, expect, it } from "vitest";

import {
  REPORT_FOCUS_EVENT,
  REPORT_TRADES_EVENT,
  clearReportTrades,
  focusReportTrade,
  sameSymbol,
  showReportTrades,
} from "../ocd/report-overlay.ts";

describe("run report on the chart (56.9)", () => {
  it("publishes the run's trades and a focus index on the window", () => {
    const events: CustomEvent[] = [];
    const listen = (event: Event) => events.push(event as CustomEvent);
    window.addEventListener(REPORT_TRADES_EVENT, listen);
    window.addEventListener(REPORT_FOCUS_EVENT, listen);
    try {
      showReportTrades("EUR_USD", [
        {
          symbol: "EURUSD",
          side: "long",
          lots: 0.5,
          entry: 1.1,
          exit: 1.106,
          openedAt: 1_700_000_000,
          closedAt: 1_700_000_600,
          net: 299,
        },
      ]);
      focusReportTrade(0);

      expect(events[0]!.type).toBe(REPORT_TRADES_EVENT);
      expect(events[0]!.detail.trades).toHaveLength(1);
      expect(events[1]!.type).toBe(REPORT_FOCUS_EVENT);
      expect(events[1]!.detail.index).toBe(0);

      clearReportTrades();
      expect(events[2]!.detail.symbol).toBe("");
      expect(events[2]!.detail.trades).toEqual([]);
    } finally {
      window.removeEventListener(REPORT_TRADES_EVENT, listen);
      window.removeEventListener(REPORT_FOCUS_EVENT, listen);
    }
  });

  it("treats the feed's underscore form as the chart's symbol", () => {
    expect(sameSymbol("EUR_USD", "EURUSD")).toBe(true);
    expect(sameSymbol("XAU_USD", "XAUUSD")).toBe(true);
    expect(sameSymbol("EUR_USD", "GBPUSD")).toBe(false);
  });
});

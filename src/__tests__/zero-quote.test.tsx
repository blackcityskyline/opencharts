import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import { ChartLegendHeader } from "@/pages/trading/ChartPanel";
import { api } from "@/services/api";
import * as engine from "@/services/demo/engine";

/**
 * The diagnosis recorded `Bid 0.00000 / Ask 0.00000` for up to 2.8 s after a
 * symbol switch, because `getTick` invented a zero quote for an adapter with
 * nothing to say (docs/diagnostics/2026-12-07-ui.md, symptom 3). A missing
 * quote must stay missing until a real tick.
 */
describe("a symbol switch is never primed with a zero quote", () => {
  afterEach(() => {
    engine.__resetForTests();
    setAdapter(createDemoAdapter());
  });

  it("returns null when the adapter knows no price", async () => {
    engine.__resetForTests();
    setAdapter(createDemoAdapter());
    expect(await api.getTick("EURUSD")).toBeNull();
  });

  it("returns null when the adapter has no getQuote at all", async () => {
    const adapter = createDemoAdapter();
    setAdapter({
      ...adapter,
      marketData: { ...adapter.marketData, getQuote: undefined },
    });
    expect(await api.getTick("EURUSD")).toBeNull();
  });

  it("rejects a zero quote rather than passing it on", async () => {
    const adapter = createDemoAdapter();
    setAdapter({
      ...adapter,
      marketData: {
        ...adapter.marketData,
        getQuote: async (symbol: string) => ({ symbol, bid: 0, ask: 0, timestamp: 1 }),
      },
    });
    expect(await api.getTick("EURUSD")).toBeNull();
  });

  it("passes a real quote through", async () => {
    const adapter = createDemoAdapter();
    setAdapter({
      ...adapter,
      marketData: {
        ...adapter.marketData,
        getQuote: async (symbol: string) => ({ symbol, bid: 1.1, ask: 1.2, timestamp: 7 }),
      },
    });
    expect(await api.getTick("EURUSD")).toEqual({
      symbol: "EURUSD",
      bid: 1.1,
      ask: 1.2,
      timestamp: 7,
    });
  });
});

describe("the legend never prints a zero for a quote it does not have", () => {
  const legend = { o: 1.1, h: 1.2, l: 1, c: 1.15, v: 250, change: 4.55 };

  function header(tick?: { bid: number; ask: number; timestamp: number }) {
    return render(
      <ChartLegendHeader
        selectedSymbol="EURUSD"
        timeframe="1m"
        legend={legend}
        countdown=""
        pipDigits={5}
        showOhlcLegend={false}
        showCountdown={false}
        {...(tick ? { tick } : {})}
      />,
    );
  }

  it("shows dashes for a zero tick", () => {
    header({ bid: 0, ask: 0, timestamp: 1 });
    expect(screen.queryByText("0.00000")).toBeNull();
    expect(screen.getAllByText("—")).toHaveLength(3);
  });

  it("shows the real bid and ask once a tick exists", () => {
    header({ bid: 1.1, ask: 1.2, timestamp: 1 });
    expect(screen.getByText("1.10000")).toBeInTheDocument();
    expect(screen.getByText("1.20000")).toBeInTheDocument();
  });

  it("shows the spread in pips, not price points", () => {
    header({ bid: 1.1, ask: 1.1001, timestamp: 1 });
    expect(screen.getByText("1.0")).toBeInTheDocument();
  });
});

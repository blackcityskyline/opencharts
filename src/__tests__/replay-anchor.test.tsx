import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "@/services/api";

vi.mock("@/services/queries", () => ({
  useReplaySession: () => ({
    data: {
      replaySession: {
        id: "s1",
        status: "paused",
        speed: 1,
        cursorTimestamp: null,
        sessionDate: "2026-11-03",
      },
      tickBuffer: [
        { t: 1_793_667_600_000, o: 1.1, h: 1.101, l: 1.099, c: 1.1, v: 1 },
      ],
      tradeEvents: [],
      meta: { primarySymbol: null, sessionDate: "2026-11-03", tickCount: 1 },
    },
  }),
}));

import { useReplayChartData } from "@/pages/trading/useReplayChartData";
import { useTradingStore } from "@/services/store";

const SYMBOL = {
  id: "EURUSD",
  name: "EURUSD",
  displayName: "EUR/USD",
  category: "FOREX",
  contractSize: 100_000,
  tickSize: 0.00001,
  tickValue: 0.1,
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
  rolloverAnchor: "calendar_day",
};

describe("replay bucket anchor (56.4a)", () => {
  beforeEach(() => {
    vi.spyOn(api, "getCandles").mockResolvedValue([]);
    act(() => {
      useTradingStore.setState({
        isReplaying: true,
        replaySessionDate: "2026-11-03",
        replayCursorTimestamp: 1_793_667_600_000,
        selectedSymbol: "EURUSD",
        symbols: [SYMBOL] as never[],
      });
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    act(() => {
      useTradingStore.setState({
        isReplaying: false,
        replaySessionDate: null,
        replayCursorTimestamp: null,
      });
    });
  });

  it("uses the symbol spec anchor and allows a per-run override", async () => {
    const derived = renderHook(() => useReplayChartData("acc1", "1d"));
    await waitFor(() =>
      expect(derived.result.current.replayCandles?.[0]?.time).toBe(1_793_656_800),
    );
    derived.unmount();

    const override = renderHook(() => useReplayChartData("acc1", "1d", "futures_day"));
    await waitFor(() =>
      expect(override.result.current.replayCandles?.[0]?.time).toBe(1_793_660_400),
    );
  });
});

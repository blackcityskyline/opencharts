import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const session = vi.hoisted(() => {
  const start = Math.floor(new Date("2026-01-02T00:00:00").getTime() / 1000);
  return {
    dayStart: start,
    tickBuffer: Array.from({ length: 10 }, (_, index) => ({
      t: (start + index * 60) * 1000,
      o: 1.1,
      h: 1.101,
      l: 1.099,
      c: 1.1,
      v: 1,
    })),
    tradeEvents: [],
  };
});
const dayStart = session.dayStart;

vi.mock("@/services/queries", () => ({
  useReplaySession: () => ({
    data: {
      replaySession: {
        id: "s1",
        status: "playing",
        speed: 1,
        cursorTimestamp: null,
        sessionDate: "2026-01-02",
      },
      tickBuffer: session.tickBuffer,
      tradeEvents: session.tradeEvents,
      meta: { primarySymbol: null, sessionDate: "2026-01-02", tickCount: session.tickBuffer.length },
    },
  }),
}));

import { api } from "@/services/api";
import { useReplayChartData } from "@/pages/trading/useReplayChartData";
import { useTradingStore } from "@/services/store";

beforeEach(() => {
  act(() => {
    useTradingStore.setState({
      isReplaying: true,
      replaySessionDate: "2026-01-02",
      replayCursorTimestamp: (dayStart + 5 * 60) * 1000,
      replayHistoryBars: null,
      selectedSymbol: "EURUSD",
      symbols: [],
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
      replayHistoryBars: null,
    });
  });
});

describe("replay first view (81.2)", () => {
  it("loads real history before the session and counts bars left of the cursor", async () => {
    const prior = Array.from({ length: 300 }, (_, index) => ({
      time: dayStart - 300 + index,
      open: 1.1,
      high: 1.101,
      low: 1.099,
      close: 1.1,
      volume: 1,
    }));
    const getCandles = vi.spyOn(api, "getCandles").mockResolvedValue(prior);
    const { result } = renderHook(() => useReplayChartData("acc1", "1m"));
    await waitFor(() => expect(getCandles).toHaveBeenCalled());
    await waitFor(() => expect(result.current.replayCandles?.length).toBe(306));
    expect(getCandles).toHaveBeenCalledWith(
      "EURUSD",
      "1m",
      360,
      expect.objectContaining({ toMs: dayStart * 1000 }),
    );
    expect(result.current.replayCandles?.[0]?.time).toBe(prior[0]!.time);
    await waitFor(() => expect(useTradingStore.getState().replayHistoryBars).toBe(305));
  });

  it("returns no replay candles and clears the count when not replaying", () => {
    act(() => {
      useTradingStore.setState({
        isReplaying: false,
        replaySessionDate: null,
        replayCursorTimestamp: null,
        replayHistoryBars: null,
      });
    });
    const { result } = renderHook(() => useReplayChartData("acc1", "1m"));
    expect(result.current.replayCandles).toBeNull();
    expect(useTradingStore.getState().replayHistoryBars).toBeNull();
  });
});

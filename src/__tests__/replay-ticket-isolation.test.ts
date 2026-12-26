import * as React from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useReplayPaperStore } from "@/pages/trading/replay-paper";
import { api } from "@/services/api";
import { usePlaceOrder } from "@/services/queries";
import { useTradingStore } from "@/services/store";

afterEach(() => {
  vi.restoreAllMocks();
  useReplayPaperStore.getState().reset();
  useTradingStore.setState({
    isReplaying: false,
    replayCursorTimestamp: null,
    activeAccountId: null,
  });
});

describe("61.14 replay ticket isolation", () => {
  it("routes the order ticket mutation to replay paper, not the broker", async () => {
    const place = vi.spyOn(api, "placeOrder").mockResolvedValue({ id: "o1" } as never);
    useReplayPaperStore.getState().reset();
    useReplayPaperStore.setState({ lastPrices: { EURUSD: 1.2 } });
    useTradingStore.setState({
      isReplaying: true,
      replayCursorTimestamp: 1_234,
      activeAccountId: "paper",
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: React.ReactNode }) =>
      React.createElement(QueryClientProvider, { client }, children);
    const { result } = renderHook(() => usePlaceOrder(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync({
        accountId: "paper",
        symbol: "EURUSD",
        side: "BUY",
        type: "MARKET",
        quantity: 0.1,
      });
    });
    expect(place).not.toHaveBeenCalled();
    expect(useReplayPaperStore.getState().trades).toHaveLength(1);
  });
});

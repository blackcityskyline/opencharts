import * as React from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PositionModifyDialog } from "@/components/trading-dialogs/PositionModifyDialog";
import { modifyLeg } from "@/lib/trade-actions";
import { PositionsPanel } from "@/pages/trading/PositionsPanel";
import { api } from "@/services/api";
import { useCreateJournalEntry } from "@/services/queries";
import { useTradingStore } from "@/services/store";

beforeEach(() => {
  localStorage.clear();
  useTradingStore.setState({ isReplaying: true, replayCursorTimestamp: 1_000 });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  useTradingStore.setState({ isReplaying: false, replayCursorTimestamp: null });
});

const LIVE_POSITION = {
  id: "p1",
  symbolName: "EURUSD",
  side: "LONG",
  quantity: 1,
  entryPrice: 1.1,
  currentPrice: 1.101,
  stopLoss: 1.09,
  takeProfit: null,
  openedAt: new Date(0).toISOString(),
};

describe("replay broker guard", () => {
  it("the position modify dialog never modifies or closes a broker position", async () => {
    const modify = vi.spyOn(api, "modifyPosition").mockResolvedValue({
      id: "p1",
    } as never);
    const close = vi.spyOn(api, "closePosition").mockResolvedValue({ success: true } as never);
    render(
      <PositionModifyDialog
        position={LIVE_POSITION}
        onClose={() => undefined}
        onSaved={() => undefined}
        isFeedConnected
      />,
    );
    const inputs = screen.getAllByRole("spinbutton");
    fireEvent.change(inputs[0]!, { target: { value: "1.11" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Save Changes" }));
    });
    fireEvent.click(screen.getByRole("button", { name: /Partial Close/ }));
    fireEvent.change(screen.getAllByRole("spinbutton").at(-1)!, { target: { value: "0.5" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Close 0.5/ }));
    });
    expect(modify).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
  });

  it("the standalone positions panel does not fetch close/cancel routes", async () => {
    const fetchSpy = vi.fn(async () => new Response(JSON.stringify({ ok: true }), { status: 200 }));
    vi.stubGlobal("fetch", fetchSpy);
    const state = {
      accounts: [
        {
          id: "acct",
          label: "Account",
          platform: "oanda",
          mode: "live",
          groupName: "",
          tags: [],
          tradingEnabled: true,
        },
      ],
      selected: ["acct"],
      positions: {
        acct: [
          {
            id: "p1",
            accountId: "acct",
            symbol: "EURUSD",
            side: "long",
            lots: 1,
            entry: 1.1,
            stop: 1.09,
            take: null,
            openedAt: 0,
            confirmed: true,
          },
        ],
      },
      orders: {},
      balances: {},
      managed: {},
      connected: true,
      lastSync: 1,
      error: null,
    };
    const store = {
      getState: () => state,
      subscribe: () => () => undefined,
      resync: vi.fn(async () => undefined),
    };
    render(<PositionsPanel store={store as never} />);
    await act(async () => {
      fireEvent.click(screen.getByLabelText("Close EURUSD"));
    });
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("modifyLeg refuses to patch the broker while replaying", async () => {
    const fetchSpy = vi.fn(async () => new Response(JSON.stringify({ ok: true }), { status: 200 }));
    await expect(modifyLeg("acct", "p1", { stop: 1.11 }, fetchSpy as never)).rejects.toThrow(
      /replay/i,
    );
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("journal mutation hooks do not write while replaying", async () => {
    const create = vi.spyOn(api, "createJournalEntry").mockResolvedValue({ id: "j1" } as never);
    const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
    const wrapper = ({ children }: { children: React.ReactNode }) =>
      React.createElement(QueryClientProvider, { client }, children);
    const { result } = renderHook(() => useCreateJournalEntry(), { wrapper });
    await act(async () => {
      await expect(
        result.current.mutateAsync({ accountId: "acct", notes: "during replay" }),
      ).rejects.toThrow(/replay/i);
    });
    expect(create).not.toHaveBeenCalled();
  });
});

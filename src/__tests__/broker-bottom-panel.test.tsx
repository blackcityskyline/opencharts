import { useState } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BottomPanel } from "@/pages/trading/BottomPanel";
import { tradingStore } from "@/lib/trading-store";

function makeState(overrides: Record<string, unknown> = {}) {
  return {
    accounts: [
      {
        id: "ct1",
        label: "cTrader demo",
        platform: "ctrader",
        mode: "demo",
        groupName: "",
        tags: [],
        tradingEnabled: true,
        status: "connected",
        statusReason: "",
      },
    ],
    selected: ["ct1"],
    positions: {
      ct1: [
        {
          id: "p1",
          accountId: "ct1",
          symbol: "EURUSD",
          side: "buy",
          lots: 0.2,
          entry: 1.1,
          stop: 1.09,
          take: 1.12,
          openedAt: 1_700_000_000,
          confirmed: true,
        },
      ],
    },
    orders: { ct1: [] },
    balances: {
      ct1: { balance: 10_000, equity: 10_020, marginUsed: 200, freeMargin: 9_820, confirmed: true },
    },
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
    ...overrides,
  };
}

function renderPanel(props: Partial<React.ComponentProps<typeof BottomPanel>> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  function Harness() {
    const [tab, setTab] = useState<React.ComponentProps<typeof BottomPanel>["tab"]>(
      props.tab ?? "positions",
    );
    return (
      <BottomPanel
        symbol="EURUSD"
        tab={tab}
        onTabChange={setTab}
        positions={[]}
        orders={[]}
        accountId={null}
        journalEntries={[]}
        journalLoading={false}
        onCreateJournal={() => {}}
        onUpdateJournal={() => {}}
        onDeleteJournal={() => {}}
        {...props}
      />
    );
  }
  return render(
    <QueryClientProvider client={client}>
      <Harness />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
  localStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

describe("77.1 bottom panel reads the selected broker account", () => {
  it("shows the broker account name and server position rows", () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(makeState() as never);
    renderPanel();
    expect(screen.getByText("cTrader demo")).toBeTruthy();
    expect(screen.getByText("EURUSD")).toBeTruthy();
    expect(screen.queryByText("Demo Account")).toBeNull();
    expect(screen.getByRole("button", { name: /Transactions/ })).toBeTruthy();
  });

  it("shows an unavailable account reason instead of No open positions", () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(
      makeState({
        accounts: [
          {
            id: "ct1",
            label: "cTrader demo",
            platform: "ctrader",
            mode: "demo",
            groupName: "",
            tags: [],
            tradingEnabled: true,
            status: "unavailable",
            statusReason: "venue down",
          },
        ],
        positions: { ct1: [] },
      }) as never,
    );
    renderPanel();
    expect(screen.getByText(/venue down/)).toBeTruthy();
    expect(screen.queryByText(/No open positions/)).toBeNull();
  });

  it("loads Trade History and Transactions from the server journal", async () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(makeState() as never);
    const fetchMock = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("/api/journal/trades/t1")) {
        return new Response(
          JSON.stringify({
            id: "t1",
            accountId: "ct1",
            symbol: "GBPUSD",
            side: "buy",
            openedAt: 1_700_000_000,
            closedAt: 1_700_000_600,
            status: "closed",
            lotsTotal: 0.2,
            entryAvg: 1.1,
            exitAvg: 1.101,
            initialStop: 1.09,
            initialTake: null,
            riskAmount: null,
            gross: 20,
            commission: 0,
            swap: 0,
            net: 20,
            rMultiple: null,
            mae: null,
            mfe: null,
            maeTicks: null,
            mfeTicks: null,
            maeR: null,
            mfeR: null,
            pendingContext: false,
            session: null,
            weekday: null,
            setup: null,
            rating: null,
            starred: false,
            source: "broker",
            closeTimeUnknown: false,
            entryTimeUnknown: false,
            createdAt: 1_700_000_000,
            updatedAt: 1_700_000_600,
            tags: [],
            viewState: null,
            notes: [],
            attachments: [],
            fills: [
              {
                ts: 1_700_000_000,
                kind: "entry",
                side: "buy",
                price: 1.1,
                lots: 0.2,
                gross: 0,
                commission: 0,
                swap: 0,
              },
            ],
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      if (url.includes("/api/journal/trades")) {
        return new Response(
          JSON.stringify({
            trades: [
              {
                id: "t1",
                accountId: "ct1",
                symbol: "GBPUSD",
                side: "buy",
                openedAt: 1_700_000_000,
                closedAt: 1_700_000_600,
                status: "closed",
                lotsTotal: 0.2,
                entryAvg: 1.1,
                exitAvg: 1.101,
                initialStop: 1.09,
                initialTake: null,
                riskAmount: null,
                gross: 20,
                commission: 0,
                swap: 0,
                net: 20,
                rMultiple: null,
                mae: null,
                mfe: null,
                maeTicks: null,
                mfeTicks: null,
                maeR: null,
                mfeR: null,
                pendingContext: false,
                session: null,
                weekday: null,
                setup: null,
                rating: null,
                starred: false,
                source: "broker",
                closeTimeUnknown: false,
                entryTimeUnknown: false,
                createdAt: 1_700_000_000,
                updatedAt: 1_700_000_600,
                tags: [],
              },
            ],
            total: 1,
            limit: 100,
            offset: 0,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ error: { message: "unexpected" } }), { status: 404 });
    });
    vi.stubGlobal("fetch", fetchMock);
    renderPanel();
    fireEvent.click(screen.getByRole("button", { name: /Trade History/ }));
    await waitFor(() => expect(screen.getByText("GBPUSD")).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: /Transactions/ }));
    await waitFor(() => expect(screen.getByText("entry")).toBeTruthy());
    expect(fetchMock.mock.calls.some(([input]) => String(input).includes("/api/journal/trades"))).toBe(true);
  });
});

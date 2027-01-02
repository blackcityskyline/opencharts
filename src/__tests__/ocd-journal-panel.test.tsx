import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { OcdJournalPanel } from "@/pages/trading/OcdJournalPanel";
import { useAuthStore } from "@/services/store";

const STATS = {
  count: 2,
  wins: 1,
  losses: 1,
  winRate: 0.5,
  avgWin: 100,
  avgLoss: -50,
  avgR: 0.6,
  expectancy: 25,
  profitFactor: 2,
  gross: 50,
  net: 50,
  maxDrawdown: 20,
  best: 100,
  worst: -50,
  equity: [
    { ts: 1_700_000_000, net: 0 },
    { ts: 1_700_100_000, net: 50 },
  ],
};

const TRADE = {
  id: "t1",
  accountId: "acc-1",
  symbol: "EURUSD",
  side: "buy",
  openedAt: 1_700_000_000,
  closedAt: 1_700_100_000,
  status: "closed",
  lotsTotal: 1.5,
  entryAvg: 1.1,
  exitAvg: 1.12,
  initialStop: 1.09,
  initialTake: 1.13,
  riskAmount: 100,
  gross: 300,
  commission: -2,
  swap: 0,
  net: 298,
  rMultiple: 2.98,
  mae: 1.095,
  mfe: 1.125,
  session: "london",
  weekday: 2,
  setup: "Breakout",
  rating: 4,
  starred: true,
  source: "broker",
  closeTimeUnknown: false,
  entryTimeUnknown: false,
  createdAt: 1,
  updatedAt: 2,
  tags: [{ id: "tag-1", name: "A+", color: null }],
};

interface Recorded {
  url: URL;
}

function install(options: {
  trades?: unknown[];
  total?: number;
  stats?: unknown;
  tradesStatus?: number;
  error?: string;
}): Recorded[] {
  const recorded: Recorded[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://ocd.test");
      recorded.push({ url });
      const json = (body: unknown, status = 200) =>
        new Response(JSON.stringify(body), {
          status,
          headers: { "content-type": "application/json" },
        });
      if (url.pathname === "/api/accounts") {
        return json([
          {
            id: "acc-1",
            label: "Practice",
            platform: "oanda",
            mode: "demo",
            groupName: "Prop",
            tags: [],
            policyNote: "",
            hasSecret: true,
            tradingEnabled: true,
            createdAt: 1,
          },
        ]);
      }
      if (url.pathname === "/api/journal/tags") {
        return json([{ id: "tag-1", name: "A+", color: null }]);
      }
      if (url.pathname === "/api/journal/stats") {
        return json(options.stats ?? { stats: STATS });
      }
      if (url.pathname === "/api/journal/trades") {
        if (options.tradesStatus) {
          return json({ error: { message: options.error ?? "journal failed" } }, options.tradesStatus);
        }
        return json({
          trades: options.trades ?? [TRADE],
          total: options.total ?? (options.trades ?? [TRADE]).length,
          limit: 100,
          offset: 0,
        });
      }
      return json({}, 404);
    }),
  );
  return recorded;
}

const last = (recorded: Recorded[], path: string): URL | undefined =>
  [...recorded].reverse().find((entry) => entry.url.pathname === path)?.url;

afterEach(() => {
  vi.unstubAllGlobals();
});

it("renders the stats strip and the trade table", async () => {
  install({});
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  expect(await screen.findByText("EURUSD")).toBeTruthy();
  expect(screen.getByText("50.0%")).toBeTruthy();
  expect(screen.getByText("$298.00")).toBeTruthy();
  expect(screen.getByText("1d 3h")).toBeTruthy();
  expect(within(screen.getByRole("table")).getByText("Practice")).toBeTruthy();
  expect(screen.getByText("Breakout")).toBeTruthy();
  expect(within(screen.getByRole("table")).getByText("A+")).toBeTruthy();
  expect(screen.getByLabelText("Equity curve")).toBeTruthy();
});

it("sends the filters to the server", async () => {
  const recorded = install({});
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  await screen.findByText("EURUSD");

  fireEvent.change(screen.getByLabelText("Symbol filter"), { target: { value: "eurusd" } });
  await waitFor(() => expect(last(recorded, "/api/journal/trades")?.searchParams.get("symbol")).toBe("EURUSD"));

  fireEvent.change(screen.getByLabelText("Setup filter"), { target: { value: "Breakout" } });
  await waitFor(() => expect(last(recorded, "/api/journal/trades")?.searchParams.get("setup")).toBe("Breakout"));

  fireEvent.change(screen.getByLabelText("Side filter"), { target: { value: "sell" } });
  await waitFor(() => expect(last(recorded, "/api/journal/trades")?.searchParams.get("side")).toBe("sell"));

  fireEvent.change(screen.getByLabelText("Result filter"), { target: { value: "win" } });
  await waitFor(() => expect(last(recorded, "/api/journal/trades")?.searchParams.get("result")).toBe("win"));

  fireEvent.change(screen.getByLabelText("From date"), { target: { value: "2026-01-02" } });
  await waitFor(() =>
    expect(last(recorded, "/api/journal/trades")?.searchParams.get("from")).toBe(
      String(Math.floor(Date.parse("2026-01-02T00:00:00Z") / 1000)),
    ),
  );

  fireEvent.change(screen.getByLabelText("Account"), { target: { value: "group:Prop" } });
  await waitFor(() => expect(last(recorded, "/api/journal/trades")?.searchParams.get("group")).toBe("Prop"));
  expect(last(recorded, "/api/journal/trades")?.searchParams.get("accounts")).toBeNull();
});

it("switches grouping and shows the per-group summary", async () => {
  const recorded = install({
    stats: {
      stats: STATS,
      groupBy: "tag",
      groups: [{ key: "A+", stats: { ...STATS, count: 2, net: 50 } }],
    },
  });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  await screen.findByText("EURUSD");

  await userEvent.selectOptions(screen.getByLabelText("Group by"), "tag");

  await waitFor(() => expect(last(recorded, "/api/journal/stats")?.searchParams.get("groupBy")).toBe("tag"));
  expect(await screen.findByText(/A\+:/)).toBeTruthy();
});

it("shows an unknown hold when the entry time is unknown", async () => {
  install({ trades: [{ ...TRADE, entryTimeUnknown: true }] });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  await screen.findByText("EURUSD");
  expect(screen.queryByText("1d 3h")).toBeNull();
  expect(within(screen.getByRole("table")).getAllByText("?").length).toBeGreaterThan(0);
});

it("names the trades whose costs the venue never stated", async () => {
  install({ stats: { stats: { ...STATS, costsUnknown: 1 } } });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  expect(await screen.findByText(/Costs unknown/)).toHaveTextContent("1");
});

it("shows an empty state", async () => {
  install({ trades: [], total: 0 });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  expect(await screen.findByText("No trades match these filters.")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Open order ticket" })).toBeTruthy();
});

it("shows the server's error", async () => {
  install({ tradesStatus: 500, error: "journal is down" });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  expect(await screen.findByRole("alert")).toHaveTextContent("journal is down");
});

it("remembers the account filter per viewer", async () => {
  localStorage.clear();
  useAuthStore.setState({ user: { id: "journal-u1" } as never });
  install({});
  const first = render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  await screen.findByText("EURUSD");
  fireEvent.change(screen.getByLabelText("Account"), { target: { value: "group:Prop" } });
  await waitFor(() => expect((screen.getByLabelText("Account") as HTMLSelectElement).value).toBe("group:Prop"));
  first.unmount();

  const recorded = install({});
  const second = render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  expect((await screen.findByLabelText("Account") as HTMLSelectElement).value).toBe("group:Prop");
  await waitFor(() => expect(recorded.some((row) => row.url.searchParams.get("group") === "Prop")).toBe(true));
  second.unmount();

  useAuthStore.setState({ user: { id: "journal-u2" } as never });
  install({});
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  expect((await screen.findByLabelText("Account") as HTMLSelectElement).value).toBe("all");
  useAuthStore.setState({ user: null });
  localStorage.clear();
});


it("reads paper and broker trades together and shows the source on each row", async () => {
  const recorded = install({
    trades: [
      TRADE,
      { ...TRADE, id: "t2", source: "paper", accountId: "lab-1", symbol: "GBPUSD" },
    ],
  });
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);

  await screen.findByText("GBPUSD");
  expect(last(recorded, "/api/journal/trades")?.searchParams.get("includePaper")).toBe("true");
  const table = screen.getByRole("table");
  expect(within(table).getByText("Source")).toBeTruthy();
  expect(within(table).getAllByText("paper").length).toBeGreaterThan(0);
  expect(within(table).getAllByText("broker").length).toBeGreaterThan(0);
});

it("offers the paper source in the source filter", async () => {
  install({});
  render(<OcdJournalPanel baseUrl="http://ocd.test" />);
  await screen.findByText("EURUSD");
  const filter = screen.getByLabelText("Source filter") as HTMLSelectElement;
  expect([...filter.options].map((option) => option.value)).toContain("paper");
});

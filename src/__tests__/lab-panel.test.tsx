import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

// The panel's live reload hangs off the OCD socket's trade listener; the
// socket half of that path is pinned in ocd-sync.test.ts.
const trades = vi.hoisted(() => new Set<(trade: { account: string }) => void>());
vi.mock("@/ocd/sync", () => ({
  onOcdTrade: (listener: (trade: { account: string }) => void) => {
    trades.add(listener);
    return () => trades.delete(listener);
  },
}));

import { LabPanel } from "@/pages/trading/LabPanel";

const COST = {
  spread: "fixed",
  spreadPips: 1.2,
  commissionPerLot: 7,
  swap: true,
  slippagePips: 0.3,
};
const LIMITS = {
  maxDailyLoss: null,
  maxTotalDrawdown: null,
  maxOpenPositions: null,
  maxLots: null,
  allowedSymbols: [],
  tradingHours: null,
};

function account(id: string, label: string) {
  return {
    id,
    label,
    platform: "paper",
    mode: "demo",
    groupName: "",
    tags: [],
    policyNote: "",
    hasSecret: false,
    tradingEnabled: true,
    createdAt: 1,
    description: "",
    goal: id === "a1" ? "does the London breakout hold" : "",
    hypothesis: "",
    leverage: 30,
    costModel: COST,
    limits: LIMITS,
    kind: "strategy",
    status: "active",
    statusReason: "",
    period: 0,
  };
}

const STATS = {
  count: 3,
  wins: 2,
  losses: 1,
  winRate: 2 / 3,
  avgWin: 100,
  avgLoss: -50,
  avgR: 0.6,
  expectancy: 25,
  profitFactor: 2,
  gross: 90,
  net: 90,
  maxDrawdown: 20,
  best: 100,
  worst: -50,
  equity: [{ ts: 1, net: 90 }],
};

const TRADE = {
  id: "t1",
  accountId: "a1",
  symbol: "EURUSD",
  side: "buy",
  openedAt: 1_700_000_000,
  closedAt: null,
  status: "open",
  lotsTotal: 1,
  entryAvg: 1.101,
  exitAvg: null,
  net: 90,
};

interface Row {
  account?: ReturnType<typeof account>;
  balance?: number;
  equity?: number;
  openPositions?: number;
  positions?: unknown[];
  curve?: unknown[];
}

function install(current: { rows: Row[] }) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo) => {
      const url = new URL(String(input), "http://ocd.test");
      const json = (body: unknown, status = 200) =>
        new Response(JSON.stringify(body), {
          status,
          headers: { "Content-Type": "application/json" },
        });
      if (url.pathname === "/api/lab/accounts") {
        return json(
          current.rows.map((row) => ({
            account: row.account ?? account("a1", "London breakout"),
            balance: row.balance ?? 10_000,
            equity: row.equity ?? 10_000,
            openPositions: row.openPositions ?? 0,
            drawdown: 10_000 - (row.equity ?? 10_000),
          })),
        );
      }
      if (url.pathname.startsWith("/api/lab/accounts/")) {
        const id = url.pathname.split("/").pop()!;
        const row = current.rows.find((one) => (one.account as { id?: string })?.id === id);
        return json({
          account: row?.account ?? account("a1", "London breakout"),
          balance: row?.balance ?? 10_000,
          equity: row?.equity ?? 10_000,
          initialBalance: 10_000,
          drawdown: 10_000 - (row?.equity ?? 10_000),
          positions: row?.positions ?? [],
          curve: row?.curve ?? [
            { ts: 1, period: 0, kind: "deposit", balance: 10_000, equity: 10_000 },
          ],
        });
      }
      if (url.pathname === "/api/journal/stats") {
        const groupBy = url.searchParams.get("groupBy");
        if (groupBy) {
          return json({
            stats: STATS,
            groupBy,
            groups: [{ key: groupBy === "session" ? "london" : "EURUSD", stats: STATS }],
          });
        }
        return json({ stats: STATS });
      }
      if (url.pathname === "/api/journal/trades") {
        return json({ trades: [TRADE], total: 1, limit: 20, offset: 0 });
      }
      return json({}, 404);
    }),
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
});

it("says so when the lab has no account yet", async () => {
  install({ rows: [] });
  render(<LabPanel baseUrl="http://ocd.test" />);
  expect(await screen.findByText(/No lab accounts yet/)).toBeTruthy();
});

it("shows the account, its curve, drawdown, stats and the swap note", async () => {
  install({
    rows: [
      {
        equity: 10_090,
        positions: [{ id: "p1", symbol: "EURUSD", side: "buy", lots: 1, entry: 1.101 }],
        curve: [
          { ts: 1, period: 0, kind: "fill", balance: 10_000, equity: 10_000 },
          { ts: 2, period: 0, kind: "sample", balance: 10_000, equity: 10_090 },
        ],
      },
    ],
  });
  const { container } = render(<LabPanel baseUrl="http://ocd.test" />);

  expect((await screen.findAllByText("London breakout")).length).toBeGreaterThan(0);
  expect(screen.getAllByText(/DD/).length).toBeGreaterThan(0);
  expect(await screen.findByText("EURUSD")).toBeTruthy();
  // 52.7: a result must never read as swap-inclusive.
  expect(screen.getByText("swap: not charged")).toBeTruthy();
  expect(container.querySelectorAll("polyline").length).toBeGreaterThan(0);
  await waitFor(() => expect(screen.getByText("66.7%")).toBeTruthy());
});

it("updates live when a fill lands for an account on screen", async () => {
  const rows: Row[] = [{ equity: 10_000, account: account("a1", "London breakout") }];
  install({ rows });
  render(<LabPanel baseUrl="http://ocd.test" />);
  expect((await screen.findAllByText("$10000.00")).length).toBeGreaterThan(0);

  rows[0]!.equity = 10_090;
  act(() => {
    for (const listener of trades) listener({ account: "a1" });
  });

  await waitFor(() => expect(screen.getAllByText("$10090.00").length).toBeGreaterThan(0));
});

it("compares two accounts on one curve normalized to their starting equity", async () => {
  install({
    rows: [
      {
        account: account("a1", "First"),
        equity: 11_000,
        curve: [
          { ts: 1, period: 0, kind: "fill", balance: 10_000, equity: 10_000 },
          { ts: 2, period: 0, kind: "sample", balance: 10_000, equity: 11_000 },
        ],
      },
      {
        account: account("a2", "Second"),
        equity: 9_500,
        // The first row is a losing fill; the base is still 10 000.
        curve: [
          { ts: 1, period: 0, kind: "fill", balance: 10_000, equity: 9_800 },
          { ts: 2, period: 0, kind: "sample", balance: 10_000, equity: 9_500 },
        ],
      },
    ],
  });
  render(<LabPanel baseUrl="http://ocd.test" />);

  await userEvent.click(await screen.findByLabelText("Compare First"));
  await userEvent.click(screen.getByLabelText("Compare Second"));

  const chart = await screen.findByLabelText("Equity compare");
  await waitFor(() => expect(chart.querySelectorAll("polyline").length).toBe(2));
  expect(chart.textContent).toContain("First 10.00%");
  // −5 %, not −3 % from the 9 800 first sample.
  expect(chart.textContent).toContain("Second -5.00%");
});

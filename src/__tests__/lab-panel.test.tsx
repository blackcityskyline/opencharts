import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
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
import { useAuthStore } from "@/services/store";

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
    tags: [] as string[],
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
  orders?: unknown[];
  curve?: unknown[];
  unpriced?: string[];
}

interface Recorded {
  method: string;
  path: string;
  body?: string;
  headers?: Record<string, string>;
}

const ORDERS: Array<{ id: string; symbol: string; side: string; kind: string; lots: number; price: number | null; stop: number | null; take: number | null; status: string }> = [];

function install(
  current: {
    rows: Row[];
    sessions?: unknown[];
    trades?: unknown[];
    confirm?: boolean;
    notes?: Array<{ id: string; accountId: string; ts: number; body: string }>;
  },
  detailGate?: Promise<void>,
): Recorded[] {
  const calls: Recorded[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo, init?: RequestInit) => {
      const url = new URL(String(input), "http://ocd.test");
      calls.push({
        method: init?.method ?? "GET",
        path: url.pathname,
        body: init?.body as string | undefined,
        headers: (init?.headers as Record<string, string> | undefined) ?? undefined,
      });
      const json = (body: unknown, status = 200) =>
        new Response(JSON.stringify(body), {
          status,
          headers: { "Content-Type": "application/json" },
        });
      if (
        /^\/api\/accounts\/[^/]+$/.test(url.pathname) &&
        (init?.method ?? "GET") === "PATCH"
      ) {
        const id = url.pathname.split("/")[3]!;
        const payload = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
        const row = current.rows.find((one) => one.account?.id === id);
        if (row?.account && Array.isArray(payload.tags)) {
          row.account = { ...row.account, tags: payload.tags as string[] };
          return json(row.account);
        }
        return json(row?.account ?? account(id, "Lab"), 200);
      }
      if (
        url.pathname.startsWith("/api/accounts/") &&
        url.pathname.endsWith("/notes") &&
        (init?.method ?? "GET") === "POST"
      ) {
        const id = url.pathname.split("/")[3]!;
        const payload = JSON.parse(String(init?.body ?? "{}")) as { body?: string };
        const note = {
          id: `note-${(current.notes?.length ?? 0) + 1}`,
          accountId: id,
          ts: 1_700_000_123,
          body: String(payload.body ?? ""),
        };
        current.notes = [...(current.notes ?? []), note];
        return json({ id: note.id, ts: note.ts, body: note.body });
      }
      if (
        url.pathname.includes("/notes/") &&
        (init?.method ?? "GET") === "PATCH"
      ) {
        const parts = url.pathname.split("/");
        const id = parts[3]!;
        const noteId = parts[5]!;
        const payload = JSON.parse(String(init?.body ?? "{}")) as { body?: string };
        const note = (current.notes ?? []).find((one) => one.id === noteId);
        if (note) note.body = String(payload.body ?? note.body);
        return json({ id: noteId, accountId: id, ts: note?.ts ?? 1, body: note?.body ?? "" });
      }
      if (url.pathname.includes("/notes/") && init?.method === "DELETE") {
        const parts = url.pathname.split("/");
        const noteId = parts[5]!;
        current.notes = (current.notes ?? []).filter((one) => one.id !== noteId);
        return json({ deleted: true });
      }
      if (url.pathname === "/api/accounts" && (init?.method ?? "GET") === "POST") {
        const payload = JSON.parse(String(init?.body ?? "{}")) as {
          label?: string;
          startingBalance?: number;
          currency?: string;
          tags?: string[];
          description?: string;
          goal?: string;
        };
        const created = {
          ...account("a-new", String(payload.label ?? "Paper lab")),
          tags: payload.tags ?? [],
          description: payload.description ?? "",
          goal: payload.goal ?? "",
        };
        current.rows.push({
          account: created,
          balance: payload.startingBalance ?? 10_000,
          equity: payload.startingBalance ?? 10_000,
        });
        return json(created);
      }
      if (url.pathname === "/api/replay/sessions") {
        if ((init?.method ?? "GET") === "DELETE") {
          const id = url.pathname.split("/").pop() ?? "";
          current.sessions = (current.sessions ?? []).filter(
            (row) => (row as { id?: string }).id !== id,
          );
          return json({ deleted: true, trades: 1 });
        }
        return json(current.sessions ?? []);
      }
      if (url.pathname.startsWith("/api/replay/sessions/") && init?.method === "DELETE") {
        const id = url.pathname.split("/").pop() ?? "";
        current.sessions = (current.sessions ?? []).filter(
          (row) => (row as { id?: string }).id !== id,
        );
        return json({ deleted: true, trades: 1 });
      }
      if (url.pathname.endsWith("/clone")) {
        const source = current.rows.find((one) => url.pathname.includes(one.account?.id ?? "?"))
          ?.account;
        return json({ ...(source ?? account("copy", "Copy")), id: "copy", label: "Copy (clone)" });
      }
      if (url.pathname.endsWith("/finish")) {
        const owner = current.rows.find((one) => url.pathname.includes(one.account?.id ?? "?"));
        return json({ ...(owner?.account ?? account("a1", "First")), status: "finished" });
      }
      if (url.pathname === "/api/trading/orders") {
        const order = {
          id: "o-new",
          symbol: "EURUSD",
          side: "buy",
          kind: "market",
          lots: 0.1,
          price: null,
          stop: null,
          take: null,
          status: "filled",
        };
        ORDERS.push(order);
        return json({ order: { order_id: "o-new", status: "filled" } });
      }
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
        if (detailGate) await detailGate;
        const id = url.pathname.split("/").pop()!;
        const row = current.rows.find((one) => (one.account as { id?: string })?.id === id);
        return json({
          account: row?.account ?? account("a1", "London breakout"),
          balance: row?.balance ?? 10_000,
          equity: row?.equity ?? 10_000,
          initialBalance: 10_000,
          drawdown: 10_000 - (row?.equity ?? 10_000),
          positions: row?.positions ?? [],
          orders: row?.orders ?? [],
          notes: (current.notes ?? [])
            .filter((note) => note.accountId === id)
            .map((note) => ({ id: note.id, ts: note.ts, body: note.body })),
          unpriced: row?.unpriced ?? [],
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
        const list = current.trades ?? [TRADE];
        return json({ trades: list, total: list.length, limit: 20, offset: 0 });
      }
      return json({}, 404);
    }),
  );
  return calls;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

async function openManage() {
  await userEvent.click(await screen.findByRole("button", { name: "Manage accounts…" }));
  return screen.getByRole("dialog", { name: "Manage lab accounts" });
}

async function clickLabTab(name: string) {
  await userEvent.click(screen.getByRole("tab", { name }));
}

it("says so when the lab has no account yet", async () => {
  install({ rows: [] });
  render(<LabPanel baseUrl="http://ocd.test" />);
  expect(await screen.findByText(/No lab accounts yet/)).toBeInTheDocument();
});

it("creates the first lab account from the inline form with prefilled defaults", async () => {
  localStorage.clear();
  const calls = install({ rows: [] });
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);

  expect(await screen.findByText("No lab accounts yet.")).toBeInTheDocument();
  expect(screen.getByText("Chart symbol: EURUSD")).toBeInTheDocument();
  const form = screen.getByRole("form", { name: "New lab account" });
  expect(within(form).getByLabelText("Name")).toHaveValue("Paper lab");
  expect(within(form).getByLabelText("Starting balance")).toHaveValue("10000");
  expect(within(form).getByLabelText("Currency")).toHaveValue("USD");
  expect(within(form).getByLabelText("Tags")).toHaveValue("");
  expect(within(form).getByLabelText("Description (optional)")).toHaveValue("");
  expect(within(form).getByLabelText("Goal (optional)")).toHaveValue("");

  await userEvent.click(within(form).getByRole("button", { name: "New lab account" }));

  await waitFor(() => {
    const posted = calls.find((call) => call.method === "POST" && call.path === "/api/accounts");
    expect(posted).toBeTruthy();
    expect(JSON.parse(posted!.body ?? "{}")).toEqual({
      label: "Paper lab",
      platform: "paper",
      mode: "demo",
      startingBalance: 10_000,
      currency: "USD",
      accounting: "netting",
      tags: [],
      description: "",
      goal: "",
    });
  });
  expect(await screen.findByLabelText("Lab account selector")).toHaveValue("a-new");
  expect(screen.getByRole("form", { name: "Lab order ticket" })).toBeInTheDocument();
});

it("sends the typed name, balance, currency, tags, description and goal", async () => {
  localStorage.clear();
  const calls = install({ rows: [] });
  render(<LabPanel baseUrl="http://ocd.test" />);
  const form = await screen.findByRole("form", { name: "New lab account" });

  await userEvent.clear(within(form).getByLabelText("Name"));
  await userEvent.type(within(form).getByLabelText("Name"), "London open");
  await userEvent.clear(within(form).getByLabelText("Starting balance"));
  await userEvent.type(within(form).getByLabelText("Starting balance"), "2500");
  await userEvent.clear(within(form).getByLabelText("Currency"));
  await userEvent.type(within(form).getByLabelText("Currency"), "eur");
  await userEvent.type(within(form).getByLabelText("Tags"), "swing, london, swing");
  await userEvent.type(within(form).getByLabelText("Description (optional)"), "opening range");
  await userEvent.type(within(form).getByLabelText("Goal (optional)"), "hold the breakout");
  await userEvent.click(within(form).getByRole("button", { name: "New lab account" }));

  await waitFor(() => {
    const posted = calls.find((call) => call.method === "POST" && call.path === "/api/accounts");
    expect(JSON.parse(posted!.body ?? "{}")).toEqual({
      label: "London open",
      platform: "paper",
      mode: "demo",
      startingBalance: 2500,
      currency: "EUR",
      accounting: "netting",
      tags: ["swing", "london"],
      description: "opening range",
      goal: "hold the breakout",
    });
  });
});

it("says which symbol the lab chart is on", async () => {
  install({ rows: [{ account: account("a1", "First") }] });
  render(<LabPanel baseUrl="http://ocd.test" symbol="GBPUSD" />);
  expect(await screen.findByText("Chart symbol: GBPUSD")).toBeInTheDocument();
});

it("shows the account, its curve, drawdown, stats and the swap note", async () => {
  let releaseDetail!: () => void;
  const detailGate = new Promise<void>((resolve) => {
    releaseDetail = resolve;
  });
  install({
    rows: [
      {
        account: account("a1", "London breakout"),
        equity: 10_090,
        positions: [{ id: "p1", symbol: "EURUSD", side: "buy", lots: 1, entry: 1.101 }],
        unpriced: ["EURGBP"],
        curve: [
          { ts: 1, period: 0, kind: "fill", balance: 10_000, equity: 10_000 },
          { ts: 2, period: 0, kind: "sample", balance: 10_000, equity: 10_090 },
        ],
      },
    ],
  }, detailGate);
  const { container } = render(<LabPanel baseUrl="http://ocd.test" />);

  await screen.findByLabelText("Lab account selector");
  const manage = await openManage();
  const list = await screen.findByRole("list", { name: "Lab accounts" });
  expect(await within(list).findByText("London breakout")).toBeInTheDocument();
  expect(within(list).getByText("DD $90.00")).toBeInTheDocument();
  releaseDetail();
  await userEvent.click(
    within(manage).getByRole("button", { name: "Close account manager" }),
  );
  const table = await screen.findByRole("table", { name: "Open positions" });
  expect(await within(table).findByText("EURUSD")).toBeInTheDocument();
  await clickLabTab("Statistics");
  // 52.7: a result must never read as swap-inclusive.
  expect(await screen.findByText("swap: not charged")).toBeInTheDocument();
  // 70.16: the card names every cost feature that is on.
  const features = container.querySelector("[data-cost-features]")!;
  expect(features).toHaveTextContent("conversion: live cross");
  expect(features).toHaveTextContent("margin: 30x");
  expect(features).toHaveTextContent("unpriced: EURGBP");
  const curve = screen.getByLabelText("Equity curve");
  expect(curve.querySelector("polyline")?.getAttribute("points")).toMatch(/\d/);
  await waitFor(() =>
    expect(screen.getAllByText("66.7%").length).toBeGreaterThan(0),
  );
});

it("updates live when a fill lands for an account on screen", async () => {
  const rows: Row[] = [{ equity: 10_000, account: account("a1", "London breakout") }];
  install({ rows });
  render(<LabPanel baseUrl="http://ocd.test" />);
  await waitFor(() =>
    expect(screen.getByTestId("lab-summary")).toHaveTextContent("$10000.00"),
  );

  rows[0]!.equity = 10_090;
  act(() => {
    for (const listener of trades) listener({ account: "a1" });
  });

  await waitFor(() =>
    expect(screen.getByTestId("lab-summary")).toHaveTextContent("$10090.00"),
  );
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

  await openManage();
  await userEvent.click(await screen.findByLabelText("Compare First"));
  await userEvent.click(screen.getByLabelText("Compare Second"));

  const chart = await screen.findByLabelText("Equity compare");
  await waitFor(() => expect(chart.querySelectorAll("polyline").length).toBe(2));
  expect(chart.textContent).toContain("First 10.00%");
  // −5 %, not −3 % from the 9 800 first sample.
  expect(chart.textContent).toContain("Second -5.00%");
});

it("keeps a finished account in History, read-only, and clones the settings", async () => {
  const calls = install({
    rows: [
      { account: account("a1", "First"), equity: 10_100 },
      {
        account: { ...account("a2", "Second"), status: "finished", statusReason: "done" },
        equity: 9_800,
      },
    ],
  });
  render(<LabPanel baseUrl="http://ocd.test" />);
  await openManage();

  expect(await within(screen.getByRole("dialog", { name: "Manage lab accounts" })).findByText("History")).toBeInTheDocument();
  expect(
    await within(screen.getByRole("list", { name: "Lab accounts" })).findByText("Second"),
  ).toBeInTheDocument();

  // A finished account has no Finish button; a live one does. The first
  // account's goal text is only in its detail, so it is the "detail loaded"
  // marker — the placeholder alone would still be replaced by the old detail.
  await userEvent.click(screen.getAllByRole("button", { name: /Second/ })[0]!);
  await waitFor(() =>
    expect(screen.queryByText("does the London breakout hold")).toBeNull(),
  );
  expect(screen.queryByRole("button", { name: "Finish" })).toBeNull();

  await userEvent.click(screen.getAllByRole("button", { name: /First/ })[0]!);
  expect(await screen.findByText("does the London breakout hold")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Finish" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Clone" }));
  const form = screen.getByLabelText("Clone account");
  await userEvent.click(within(form).getByLabelText("copy the goal text"));
  await userEvent.click(within(form).getByRole("button", { name: "Clone" }));

  await waitFor(() => {
    const posted = calls.find((call) => call.method === "POST" && call.path.endsWith("/clone"));
    expect(posted?.path).toBe("/api/accounts/a1/clone");
    expect(posted?.body).toBe(JSON.stringify({ goal: true }));
  });
});

it("finishing asks for the note and posts it", async () => {
  const calls = install({ rows: [{ account: account("a1", "First") }] });
  render(<LabPanel baseUrl="http://ocd.test" />);

  await openManage();
  await userEvent.click(await screen.findByRole("button", { name: "Finish" }));
  await userEvent.type(screen.getByLabelText("Closing note"), "the range did not hold");
  await userEvent.click(
    within(screen.getByLabelText("Finish account")).getByRole("button", { name: "Finish" }),
  );

  await waitFor(() => {
    const posted = calls.find((call) => call.method === "POST" && call.path.endsWith("/finish"));
    expect(posted?.path).toBe("/api/accounts/a1/finish");
    expect(posted?.body).toBe(JSON.stringify({ note: "the range did not hold" }));
  });
});

it("remembers the selected lab account per viewer", async () => {
  localStorage.clear();
  useAuthStore.setState({ user: { id: "lab-u1" } as never });
  const rows: Row[] = [
    { account: account("a1", "First") },
    { account: account("a2", "Second") },
  ];
  const first = install({ rows });
  const view = render(<LabPanel baseUrl="http://ocd.test" />);
  const selector = await screen.findByLabelText("Lab account selector");
  await userEvent.selectOptions(selector, "a2");
  await waitFor(() =>
    expect(first.some((call) => call.path === "/api/lab/accounts/a2")).toBe(true),
  );
  view.unmount();

  const second = install({ rows });
  const again = render(<LabPanel baseUrl="http://ocd.test" />);
  await waitFor(() =>
    expect(second.some((call) => call.path === "/api/lab/accounts/a2")).toBe(true),
  );
  again.unmount();

  useAuthStore.setState({ user: { id: "lab-u2" } as never });
  const other = install({ rows });
  render(<LabPanel baseUrl="http://ocd.test" />);
  await waitFor(() =>
    expect(other.some((call) => call.path === "/api/lab/accounts/a1")).toBe(true),
  );
  expect(other.some((call) => call.path === "/api/lab/accounts/a2")).toBe(false);
  useAuthStore.setState({ user: null });
  localStorage.clear();
});


it("renders the Lab bottom tabs and no table inside the sidebar", async () => {
  const calls = install({ rows: [{ account: account("a1", "First") }] });
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);
  await screen.findByLabelText("Lab account selector");
  const sidebar = screen.getByTestId("lab-sidebar");
  expect(sidebar.tagName).toBe("ASIDE");
  expect(sidebar.querySelector("table")).toBeNull();
  const tabs = within(screen.getByRole("tablist", { name: "Lab bottom tabs" }))
    .getAllByRole("tab")
    .map((tab) => tab.textContent);
  expect(tabs).toEqual([
    "Positions",
    "Orders",
    "History",
    "News",
    "Sessions",
    "Statistics",
    "Experiments",
  ]);
  await clickLabTab("Orders");
  expect(await screen.findByRole("table", { name: "Orders" })).toBeInTheDocument();
  expect(calls.length).toBeGreaterThan(0);
});

it("places an order into the selected lab account from its own ticket", async () => {
  const calls = install({
    rows: [
      {
        account: account("a1", "First"),
        orders: [
          {
            id: "o1",
            symbol: "EURUSD",
            side: "buy",
            kind: "limit",
            lots: 0.2,
            price: 1.095,
            stop: null,
            take: null,
            status: "working",
          },
        ],
      },
    ],
  });
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);

  const ticket = await screen.findByRole("form", { name: "Lab order ticket" });
  await clickLabTab("Orders");
  const orders = await screen.findByRole("table", { name: "Orders" });
  expect(within(orders).getByText("EURUSD")).toBeInTheDocument();
  expect(screen.getByLabelText("Lab account selector")).toHaveValue("a1");

  await userEvent.selectOptions(within(ticket).getByLabelText("Lab order side"), "sell");
  await userEvent.selectOptions(within(ticket).getByLabelText("Lab order type"), "limit");
  await userEvent.clear(within(ticket).getByLabelText("Lab order lots"));
  await userEvent.type(within(ticket).getByLabelText("Lab order lots"), "0.25");
  await userEvent.type(within(ticket).getByLabelText("Lab order price"), "1.105");
  await userEvent.type(within(ticket).getByLabelText("Lab order stop"), "1.11");
  await userEvent.type(within(ticket).getByLabelText("Lab order take"), "1.09");
  await userEvent.click(within(ticket).getByRole("button", { name: "Place lab order" }));

  await waitFor(() => {
    const posted = calls.find((call) => call.method === "POST" && call.path === "/api/trading/orders");
    expect(posted).toBeTruthy();
    expect(posted!.headers?.["x-ocd-account"]).toBe("a1");
    const body = JSON.parse(posted!.body ?? "{}") as Record<string, unknown>;
    expect(body.symbol).toBe("EURUSD");
    expect(body.side).toBe("sell");
    expect(body.kind).toBe("limit");
    expect(body.lots).toBe(0.25);
    expect(body.price).toBe(1.105);
    expect(body.stop).toBe(1.11);
    expect(body.take).toBe(1.09);
    expect(typeof body.idempotencyKey).toBe("string");
    expect(String(body.idempotencyKey).length).toBeLessThanOrEqual(50);
  });
});

it("shows a finished lab account read-only", async () => {
  cleanup();
  localStorage.clear();
  install({
    rows: [
      {
        account: { ...account("a2", "Done"), status: "finished", statusReason: "done" },
      },
    ],
  });
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);

  const ticket = await screen.findByRole("form", { name: "Lab order ticket" });
  await screen.findByText(/read-only/i);
  expect(within(ticket).getByRole("button", { name: "Place lab order" })).toBeDisabled();
});


it("lists replay sessions and discards one after confirmation", async () => {
  cleanup();
  localStorage.clear();
  const current = {
    rows: [{ account: account("a1", "First") }],
    sessions: [
      {
        id: "s1",
        accountId: "a1",
        symbol: "EURUSD",
        sessionDate: "2023-11-14",
        cursorTimestamp: 1_700_000_000_000,
        status: "ended",
        createdAt: 1_700_000_000,
        tradeCount: 2,
      },
    ],
  };
  const calls = install(current);
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);

  await clickLabTab("Sessions");
  const section = await screen.findByRole("region", { name: "Replay sessions" });
  expect(within(section).getByText("2023-11-14")).toBeInTheDocument();
  expect(within(section).getByText(/2 trades/)).toBeInTheDocument();
  await userEvent.click(within(section).getByRole("button", { name: "Discard session" }));

  await waitFor(() => {
    expect(
      calls.some(
        (call) => call.method === "DELETE" && call.path === "/api/replay/sessions/s1",
      ),
    ).toBe(true);
  });
  expect(confirm).toHaveBeenCalled();
  confirm.mockRestore();
});

it("shows the replay time and session on a lab trade", async () => {
  cleanup();
  localStorage.clear();
  install({
    rows: [{ account: account("a1", "First") }],
    trades: [
      {
        ...TRADE,
        id: "t-replay",
        openedAt: 1_700_000_000,
        closedAt: 1_700_000_060,
        status: "closed",
        exitAvg: 1.102,
        rMultiple: 1.5,
        net: 20,
        sessionId: "session-abc",
      },
    ],
  });
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);
  await clickLabTab("History");
  const history = await screen.findByRole("table", { name: "Lab history" });
  expect(within(history).getByText(/session-abc/)).toBeInTheDocument();
  expect(within(history).getAllByText(/2023-11-14/).length).toBeGreaterThan(0);
});


it("shows the ledger headline numbers, edits tags and keeps dated notes", async () => {
  cleanup();
  localStorage.clear();
  const current = {
    rows: [
      {
        account: { ...account("a1", "First"), tags: ["idea"] },
      },
    ],
  };
  const calls = install(current);
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);

  await screen.findByTestId("lab-summary");
  expect(screen.getByText("P&L")).toBeInTheDocument();
  expect(screen.getAllByText("Trades").length).toBeGreaterThan(0);
  expect(screen.getByText(/Avg R/)).toBeInTheDocument();
  await clickLabTab("Statistics");
  expect(screen.getAllByText("66.7%").length).toBeGreaterThan(0);
  expect(screen.getAllByText("$20.00").length).toBeGreaterThan(0);

  const tagInput = screen.getByLabelText("Add account tag");
  await userEvent.type(tagInput, "swing{enter}");
  await waitFor(() => {
    const patched = calls.find(
      (call) => call.method === "PATCH" && call.path === "/api/accounts/a1",
    );
    expect(patched?.body).toBe(JSON.stringify({ tags: ["idea", "swing"] }));
  });
  expect(await screen.findByText("swing")).toBeInTheDocument();

  const noteInput = screen.getByLabelText("New account note");
  await userEvent.type(noteInput, "first read");
  await userEvent.click(screen.getByRole("button", { name: "Add note" }));
  await waitFor(() => {
    expect(
      calls.some(
        (call) => call.method === "POST" && call.path === "/api/accounts/a1/notes",
      ),
    ).toBe(true);
    expect(screen.getByText("first read")).toBeInTheDocument();
  });
  expect(
    within(screen.getByRole("region", { name: "Account notes" })).getByText(/2023-11-14/),
  ).toBeInTheDocument();

  await userEvent.click(screen.getByRole("button", { name: "Edit note" }));
  const edit = screen.getByLabelText("Edit account note");
  await userEvent.clear(edit);
  await userEvent.type(edit, "second read");
  await userEvent.click(screen.getByRole("button", { name: "Save note" }));
  await waitFor(() => {
    expect(
      calls.some(
        (call) =>
          call.method === "PATCH" && call.path.startsWith("/api/accounts/a1/notes/"),
      ),
    ).toBe(true);
    expect(screen.getByText("second read")).toBeInTheDocument();
  });
});

it("reloads trades when a replay reveals bars that close a position", async () => {
  cleanup();
  localStorage.clear();
  const current: { rows: Row[]; trades: Array<Record<string, unknown>> } = {
    rows: [{ account: account("a1", "First") }],
    trades: [{ ...TRADE, id: "t-open", status: "open", rMultiple: null }],
  };
  install(current);
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);
  await clickLabTab("History");
  const history = await screen.findByRole("table", { name: "Lab history" });
  expect(within(history).queryByText("1.50")).toBeNull();

  current.trades = [
    {
      ...TRADE,
      id: "t-open",
      status: "closed",
      closedAt: 1_700_000_060,
      exitAvg: 1.102,
      rMultiple: 1.5,
      net: 20,
    },
  ];
  act(() => {
    window.dispatchEvent(new Event("oc-replay-sessions-changed"));
  });
  await waitFor(() => expect(within(history).getByText("1.50")).toBeInTheDocument());
});

it("a click on a trade tells the chart which ledger trade to show", async () => {
  cleanup();
  localStorage.clear();
  install({
    rows: [{ account: account("a1", "First") }],
    trades: [
      {
        ...TRADE,
        id: "t-chart",
        openedAt: 1_700_000_000,
        closedAt: 1_700_000_060,
        status: "closed",
        exitAvg: 1.102,
        initialStop: 1.09,
        initialTake: 1.11,
        rMultiple: 1.5,
        net: 20,
        sessionId: "session-abc",
      },
    ],
  });
  const heard = vi.fn();
  window.addEventListener("oc-lab-trade", heard);
  render(<LabPanel baseUrl="http://ocd.test" symbol="EURUSD" />);
  await clickLabTab("History");
  const history = await screen.findByRole("table", { name: "Lab history" });
  await userEvent.click(within(history).getByText("EURUSD"));
  expect(heard).toHaveBeenCalledTimes(1);
  const detail = (heard.mock.calls[0]![0] as CustomEvent).detail as Record<string, unknown>;
  expect(detail).toMatchObject({
    id: "t-chart",
    symbol: "EURUSD",
    side: "long",
    entry: 1.101,
    stop: 1.09,
    take: 1.11,
    exit: 1.102,
    openedAt: 1_700_000_000,
    closedAt: 1_700_000_060,
    sessionId: "session-abc",
  });
  window.removeEventListener("oc-lab-trade", heard);
});

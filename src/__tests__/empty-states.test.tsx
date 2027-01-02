import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountsPanel } from "@/pages/trading/AccountsPanel";
import { BottomPanel } from "@/pages/trading/BottomPanel";
import { LabPanel } from "@/pages/trading/LabPanel";
import { OrdersTable } from "@/pages/trading/OrdersTable";
import { PositionsTable } from "@/pages/trading/PositionsTable";
import { tradingStore } from "@/lib/trading-store";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function state(overrides: Record<string, unknown> = {}) {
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
    positions: { ct1: [] },
    orders: { ct1: [] },
    balances: {},
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
    ...overrides,
  };
}

function renderBottom(tab: "positions" | "history" | "transactions", overrides = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <BottomPanel
        symbol="EURUSD"
        tab={tab}
        onTabChange={() => {}}
        positions={[]}
        orders={[]}
        accountId={null}
        journalEntries={[]}
        journalLoading={false}
        onCreateJournal={() => {}}
        onUpdateJournal={() => {}}
        onDeleteJournal={() => {}}
      />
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
  localStorage.clear();
});

describe("bottom panel empty states (80.4)", () => {
  it("shows one sentence and one primary action for empty positions", async () => {
    const listener = vi.fn();
    window.addEventListener("oc:open-order-panel", listener);
    try {
      render(<PositionsTable positions={[]} onClose={() => {}} />);
      expect(screen.getByText("No open positions.")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Open order ticket" }));
      expect(listener).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("oc:open-order-panel", listener);
    }
  });

  it("shows one sentence and one primary action for empty orders", async () => {
    const listener = vi.fn();
    window.addEventListener("oc:open-order-panel", listener);
    try {
      render(<OrdersTable orders={[]} onCancel={() => {}} />);
      expect(screen.getByText("No pending orders.")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Open order ticket" }));
      expect(listener).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("oc:open-order-panel", listener);
    }
  });

  it("shows one sentence and one primary action when there is no trading account", async () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(
      state({ accounts: [], selected: [], positions: {}, orders: {} }) as never,
    );
    const listener = vi.fn();
    window.addEventListener("oc:open-chart-settings", listener);
    try {
      renderBottom("positions");
      expect(screen.getByText("No trading account.")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Open Trading accounts" }));
      expect((listener.mock.calls[0]![0] as CustomEvent).detail).toBe("accounts");
    } finally {
      window.removeEventListener("oc:open-chart-settings", listener);
    }
  });

  it("shows one sentence and one primary action for empty trade history", async () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(state() as never);
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        if (url.includes("/api/journal/trades")) {
          return json({ trades: [], total: 0, limit: 100, offset: 0 });
        }
        return json({ error: { message: "unexpected" } }, 404);
      }),
    );
    renderBottom("history");
    expect(await screen.findByText("No trade history yet.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open order ticket" })).toBeInTheDocument();
  });

  it("shows one sentence and one primary action for empty transactions", async () => {
    vi.spyOn(tradingStore, "getState").mockReturnValue(state() as never);
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        if (url.includes("/api/journal/trades")) {
          return json({ trades: [], total: 0, limit: 50, offset: 0 });
        }
        return json({ error: { message: "unexpected" } }, 404);
      }),
    );
    renderBottom("transactions");
    expect(await screen.findByText("No transactions yet.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open order ticket" })).toBeInTheDocument();
  });

  it("shows one sentence and one primary action when there are no trading accounts", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900, accounts: [] }),
      ),
    );
    const listener = vi.fn();
    window.addEventListener("oc:open-chart-settings", listener);
    try {
      render(<AccountsPanel baseUrl="http://ocd.test" />);
      expect(await screen.findByText("No trading account.")).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Open Trading accounts" }));
      expect((listener.mock.calls[0]![0] as CustomEvent).detail).toBe("accounts");
    } finally {
      window.removeEventListener("oc:open-chart-settings", listener);
    }
  });

  it("shows one sentence and one primary action in an empty Lab", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request) => {
        const url = String(input);
        if (url.endsWith("/api/lab/accounts")) return json([]);
        if (url.includes("/api/experiments")) return json({ runs: [] });
        return json({}, 404);
      }),
    );
    render(<LabPanel baseUrl="http://ocd.test" />);
    expect(await screen.findByText("No lab accounts yet.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "New lab account" })).toBeInTheDocument();
  });
});

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountsPanel } from "@/pages/trading/AccountsPanel";
import { BottomPanel } from "@/pages/trading/BottomPanel";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function stateResponse(accounts: unknown[]) {
  return {
    pinSet: true,
    unlocked: false,
    killSwitch: false,
    idleSecs: 900,
    accounts,
  };
}

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    },
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  localStorage.clear();
});

describe("AccountsPanel (74.4)", () => {
  it("renders one row per account from trading state with account currency", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json(
          stateResponse([
            {
              id: "a1",
              label: "Paper EUR",
              platform: "paper",
              broker: null,
              mode: "demo",
              login: null,
              currency: "EUR",
              balance: 10000,
              equity: 10025,
              marginUsed: 500,
              freeMargin: 9525,
              connected: true,
              tradingEnabled: true,
              lastUpdate: 1_766_000_000,
            },
            {
              id: "a2",
              label: "Pepperstone live",
              platform: "ctrader",
              broker: "Pepperstone",
              mode: "live",
              login: "1002",
              currency: "USD",
              balance: 5000,
              equity: 5000,
              marginUsed: 0,
              freeMargin: 5000,
              connected: true,
              tradingEnabled: false,
              lastUpdate: 1_766_000_100,
            },
          ]),
        ),
      ),
    );

    render(<AccountsPanel baseUrl="http://ocd.test" />);

    const eurRow = (await screen.findByText("Paper EUR")).closest("tr")!;
    expect(eurRow.textContent).toContain("paper");
    expect(eurRow.textContent).toContain("demo");
    expect(eurRow.textContent).toContain("EUR");
    expect(eurRow.textContent).toContain("10,000.00 EUR");
    expect(eurRow.textContent).toContain("10,025.00 EUR");
    expect(eurRow.textContent).toContain("500.00 EUR");
    expect(eurRow.textContent).toContain("9,525.00 EUR");
    expect(eurRow.textContent).toContain("connected");
    expect(eurRow.textContent).toContain("trading on");
    expect(eurRow.textContent).not.toContain("$");

    const liveRow = screen.getByText("Pepperstone live").closest("tr")!;
    expect(liveRow.textContent).toContain("Pepperstone");
    expect(liveRow.textContent).toContain("live");
    expect(liveRow.textContent).toContain("1002");
    expect(liveRow.textContent).toContain("read-only");
    expect(liveRow.textContent).toContain("trading off");
  });

  it("shows not connected and dashes for an unreachable account, never zeros", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json(
          stateResponse([
            {
              id: "a1",
              label: "Offline",
              platform: "ctrader",
              broker: "Pepperstone",
              mode: "demo",
              login: "1001",
              currency: "USD",
              balance: 0,
              equity: 0,
              marginUsed: 0,
              freeMargin: 0,
              connected: false,
              tradingEnabled: true,
              lastUpdate: null,
            },
          ]),
        ),
      ),
    );

    render(<AccountsPanel baseUrl="http://ocd.test" />);
    const row = (await screen.findByText("Offline")).closest("tr")!;
    expect(row.textContent).toContain("not connected");
    expect(row.textContent).not.toContain("0.00");
    expect(row.textContent?.match(/—/g)?.length).toBeGreaterThanOrEqual(4);
  });

  it("never puts a secret, token or password in the DOM", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json(
          stateResponse([
            {
              id: "a1",
              label: "Paper",
              platform: "paper",
              mode: "demo",
              currency: "USD",
              balance: 100,
              equity: 100,
              marginUsed: 0,
              freeMargin: 100,
              connected: true,
              tradingEnabled: true,
              secret: "sk-super-secret",
              token: "tok-super-secret",
              password: "pw-super-secret",
            },
          ]),
        ),
      ),
    );

    render(<AccountsPanel baseUrl="http://ocd.test" />);
    await screen.findByText("Paper");
    const text = document.body.textContent ?? "";
    expect(text).not.toContain("sk-super-secret");
    expect(text).not.toContain("tok-super-secret");
    expect(text).not.toContain("pw-super-secret");
  });

  it("opens the hub at accounts from Manage", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        json(
          stateResponse([
            {
              id: "a1",
              label: "Paper",
              platform: "paper",
              mode: "demo",
              currency: "USD",
              balance: 100,
              equity: 100,
              marginUsed: 0,
              freeMargin: 100,
              connected: true,
              tradingEnabled: true,
            },
          ]),
        ),
      ),
    );
    const listener = vi.fn();
    window.addEventListener("oc:open-chart-settings", listener);
    try {
      const user = userEvent.setup();
      render(<AccountsPanel baseUrl="http://ocd.test" />);
      await user.click(await screen.findByRole("button", { name: "Manage" }));
      expect(listener).toHaveBeenCalledTimes(1);
      expect((listener.mock.calls[0]![0] as CustomEvent).detail).toBe("accounts");
    } finally {
      window.removeEventListener("oc:open-chart-settings", listener);
    }
  });
});

describe("Accounts bottom tab visibility (74.4)", () => {
  function renderBottomPanel() {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={client}>
        <BottomPanel
          symbol="EURUSD"
          tab="positions"
          onTabChange={() => {}}
          positions={[]}
          orders={[]}
          accountId={null}
          journalEntries={[]}
          journalLoading={false}
          onCreateJournal={() => {}}
          onUpdateJournal={() => {}}
          onDeleteJournal={() => {}}
          onModifyPosition={() => {}}
          onModifyOrder={() => {}}
        />
      </QueryClientProvider>,
    );
  }

  it("is hidden outside the ocd build", () => {
    vi.stubEnv("VITE_OCD", "0");
    renderBottomPanel();
    expect(screen.queryByRole("button", { name: "Accounts" })).toBeNull();
  });

  it("sits after History in the ocd build", () => {
    vi.stubEnv("VITE_OCD", "1");
    renderBottomPanel();
    const labels = screen
      .getAllByRole("button")
      .map((button) => button.textContent?.trim() ?? "");
    const history = labels.indexOf("Trade History");
    const accounts = labels.indexOf("Accounts");
    expect(history).toBeGreaterThanOrEqual(0);
    expect(accounts).toBe(history + 1);
  });
});

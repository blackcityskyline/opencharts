import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { clearUnprotectedFills, getUnprotectedFills } from "@/lib/trade-actions";
import { tradingStore, type TradingState } from "@/lib/trading-store";
import { OrderPanel } from "@/pages/trading/OrderPanel";
import { toast, type ToastPayload } from "@/services/toast";
import * as engine from "@/services/demo/engine";
import { __resetBus } from "@/services/demo/bus";

const TICK = { bid: 1.1, ask: 1.1002, timestamp: 1 };

const CTRADER = {
  id: "ctrader-1",
  label: "cTrader demo",
  platform: "ctrader",
  mode: "demo",
  groupName: "",
  tags: [],
  tradingEnabled: true,
};
const PAPER = {
  id: "paper-1",
  label: "Paper",
  platform: "paper",
  mode: "demo",
  groupName: "",
  tags: [],
  tradingEnabled: true,
};

function tradingState(overrides: Partial<TradingState> = {}): TradingState {
  return {
    accounts: [CTRADER],
    selected: ["ctrader-1"],
    positions: {},
    orders: {},
    balances: {},
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
    ...overrides,
  };
}

function selectAccount(state: TradingState) {
  vi.spyOn(tradingStore, "getState").mockReturnValue(state);
}

interface Call {
  url: string;
  method: string;
  body: Record<string, unknown> | null;
  account: string | null;
}

function stubFetch(options: {
  pinSet?: boolean;
  unlocked?: boolean;
  killSwitch?: boolean;
  stateFails?: boolean;
  orderResponse?: { status: number; body: unknown };
  orderResponses?: Array<{ status: number; body: unknown }>;
} = {}) {
  const calls: Call[] = [];
  let orderCalls = 0;
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    const body =
      typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
    calls.push({
      url,
      method,
      body,
      account: new Headers(init.headers).get("x-ocd-account"),
    });
    if (url.endsWith("/api/trading/state")) {
      if (options.stateFails) {
        return new Response(JSON.stringify({ error: { message: "unavailable" } }), {
          status: 503,
          headers: { "content-type": "application/json" },
        });
      }
      return new Response(
        JSON.stringify({
          pinSet: options.pinSet ?? true,
          unlocked: options.unlocked ?? true,
          killSwitch: options.killSwitch ?? false,
          idleSecs: 900,
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }
    if (url.endsWith("/api/trading/orders") && method === "POST") {
      const response = options.orderResponses?.[orderCalls++] ??
        options.orderResponse ?? {
          status: 400,
          body: { error: { code: "bad_request", message: "venue rejected: market closed" } },
        };
      return new Response(JSON.stringify(response.body), {
        status: response.status,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  });
  vi.stubGlobal("fetch", fetchMock);
  return { calls, fetchMock };
}

function renderOrderPanel(props: Partial<React.ComponentProps<typeof OrderPanel>> = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <OrderPanel
        symbol="EURUSD"
        symbolInfo={{ name: "EURUSD", contractSize: 100_000 }}
        tick={TICK}
        accountId="demo-account"
        accountBalance={100_000}
        {...props}
      />
    </QueryClientProvider>,
  );
}

let toasts: ToastPayload[] = [];
let stopToasts: (() => void) | undefined;

beforeEach(() => {
  localStorage.clear();
  engine.__resetForTests();
  __resetBus();
  clearUnprotectedFills();
  engine.mark("BTCUSD", 50_000);
  toasts = [];
  stopToasts = toast.subscribe((entry) => toasts.push(entry));
});

afterEach(() => {
  stopToasts?.();
  stopToasts = undefined;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("OrderPanel account routing", () => {
  it("sends a cTrader order through the server with an idempotency key and shows the broker error", async () => {
    const user = userEvent.setup();
    selectAccount(tradingState());
    const { calls } = stubFetch({
      orderResponse: {
        status: 400,
        body: { error: { code: "bad_request", message: "venue rejected: market closed" } },
      },
    });
    const enginePlace = vi.spyOn(engine, "placeOrder");

    renderOrderPanel({ symbol: "EURUSD", accountId: "demo-account" });
    await user.click(screen.getByRole("button", { name: /Buy .* EURUSD/i }));

    await waitFor(() => {
      expect(calls.some((call) => call.url.endsWith("/api/trading/orders"))).toBe(true);
    });
    const order = calls.find((call) => call.url.endsWith("/api/trading/orders"))!;
    expect(order.method).toBe("POST");
    expect(order.account).toBe("ctrader-1");
    expect(order.body).toMatchObject({
      symbol: "EURUSD",
      side: "buy",
      kind: "market",
      lots: 0.1,
    });
    expect(String(order.body?.idempotencyKey)).toMatch(/^[^:]+:.+$/);

    expect(await screen.findByText("venue rejected: market closed")).toBeInTheDocument();
    expect(enginePlace).not.toHaveBeenCalled();
    expect(engine.getPositions()).toHaveLength(0);
  });

  it("reuses the idempotency key when the same ticket order is retried", async () => {
    const user = userEvent.setup();
    selectAccount(tradingState());
    const { calls } = stubFetch({
      orderResponses: [
        { status: 503, body: { error: { code: "unavailable", message: "try again" } } },
        { status: 200, body: { order: { order_id: "o1", status: "filled" } } },
        { status: 200, body: { order: { order_id: "o2", status: "filled" } } },
      ],
    });
    renderOrderPanel({ symbol: "EURUSD", accountId: "demo-account" });
    const buy = screen.getByRole("button", { name: /Buy .* EURUSD/i });
    const orderKeys = () =>
      calls
        .filter((call) => call.url.endsWith("/api/trading/orders"))
        .map((call) => String(call.body?.idempotencyKey));

    await user.click(buy);
    await waitFor(() => expect(orderKeys()).toHaveLength(1));
    await user.click(buy);
    await waitFor(() => expect(orderKeys()).toHaveLength(2));
    expect(orderKeys()[0]!.length).toBeLessThanOrEqual(50);
    expect(orderKeys()[1]).toBe(orderKeys()[0]);

    await user.click(buy);
    await waitFor(() => expect(orderKeys()).toHaveLength(3));
    expect(orderKeys()[2]).not.toBe(orderKeys()[1]);
  });

  it("keeps the browser paper path for a selected paper account and a demo crypto symbol", async () => {
    const user = userEvent.setup();
    selectAccount(tradingState({ accounts: [PAPER], selected: ["paper-1"] }));
    const { calls } = stubFetch({ pinSet: false, unlocked: false });

    renderOrderPanel({ symbol: "BTCUSD", accountId: engine.getAccount().id });
    await user.click(screen.getByRole("button", { name: /Buy .* BTCUSD/i }));

    await waitFor(() => expect(engine.getPositions()).toHaveLength(1));
    expect(engine.getPositions()[0]!.symbolName).toBe("BTCUSD");
    expect(calls.some((call) => call.url.endsWith("/api/trading/orders"))).toBe(false);
  });


  it("warns and tracks a fill the broker returned without protection", async () => {
    const user = userEvent.setup();
    selectAccount(tradingState());
    stubFetch({
      orderResponse: {
        status: 200,
        body: {
          order: {
            warning: "open without protection",
            position_id: "pos-1",
            warning_reason: "INVALID_STOP_LOSS",
          },
        },
      },
    });

    renderOrderPanel({ symbol: "EURUSD" });
    await user.click(screen.getByRole("button", { name: /Buy .* EURUSD/i }));

    await waitFor(() => expect(getUnprotectedFills()).toHaveLength(1));
    expect(getUnprotectedFills()[0]?.positionId).toBe("pos-1");
    expect(
      toasts.some((entry) => /open without protection/i.test(entry.title)),
    ).toBe(true);
  });

  it("explains that the paper engine has no symbol outside the demo list", async () => {
    const user = userEvent.setup();
    selectAccount(tradingState({ accounts: [PAPER], selected: ["paper-1"] }));
    stubFetch({ pinSet: false, unlocked: false });

    renderOrderPanel({ symbol: "EURUSD", accountId: engine.getAccount().id });
    await user.click(screen.getByRole("button", { name: /Buy .* EURUSD/i }));

    expect(await screen.findByText("paper engine has no EURUSD")).toBeInTheDocument();
    expect(screen.queryByText(/Unknown symbol/)).not.toBeInTheDocument();
    expect(
      toasts.some((entry) => /paper engine has no EURUSD/.test(entry.message)),
    ).toBe(true);
  });
});

describe("OrderPanel disabled reasons", () => {
  it("disables the ticket and says so when the selected account has trading off", async () => {
    selectAccount(
      tradingState({
        accounts: [{ ...CTRADER, tradingEnabled: false }],
      }),
    );
    stubFetch();

    renderOrderPanel({ symbol: "EURUSD" });

    expect(await screen.findByText(/Trading is off for cTrader demo/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });

  it("disables the ticket and says so when no trading PIN is set", async () => {
    selectAccount(tradingState());
    stubFetch({ pinSet: false, unlocked: false });

    renderOrderPanel({ symbol: "EURUSD" });

    expect(await screen.findByText(/No trading PIN set/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });

  it("disables the ticket when the kill switch is on", async () => {
    selectAccount(tradingState());
    stubFetch({ killSwitch: true, unlocked: false });

    renderOrderPanel({ symbol: "EURUSD" });

    expect(await screen.findByText(/Kill switch is on/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });


  it("disables the ticket when the trading status cannot be read", async () => {
    selectAccount(tradingState());
    stubFetch({ stateFails: true });

    renderOrderPanel({ symbol: "EURUSD" });

    expect(await screen.findByText(/Trading status unavailable/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });

  it("disables the ticket for a live account until 57.7", async () => {
    selectAccount(
      tradingState({
        accounts: [{ ...CTRADER, mode: "live" }],
      }),
    );
    stubFetch();

    renderOrderPanel({ symbol: "EURUSD" });

    expect(await screen.findByText(/read-only until 57.7/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });

describe("77.1 broker account selection and states", () => {
  it("lists broker accounts only and never the paper or demo account", () => {
    vi.stubEnv("VITE_OCD", "1");
    selectAccount(tradingState({ accounts: [CTRADER, PAPER], selected: ["ctrader-1"] }));
    stubFetch();
    renderOrderPanel({ symbol: "EURUSD" });
    const select = screen.getByLabelText("Trading account") as HTMLSelectElement;
    const labels = [...select.options].map((option) => option.textContent);
    expect(labels).toContain("cTrader demo");
    expect(labels).not.toContain("Paper");
  });

  it("shows no trading account and a link to Trading accounts when none exists", () => {
    vi.stubEnv("VITE_OCD", "1");
    selectAccount(tradingState({ accounts: [], selected: [] }));
    stubFetch();
    renderOrderPanel({ symbol: "EURUSD" });
    expect(screen.getByText(/no trading account/i)).toBeTruthy();
    expect(screen.getByRole("button", { name: /Trading accounts/i })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Buy .* EURUSD/i })).toBeNull();
  });

  it("shows an unlinked account's reason and disables the ticket", async () => {
    vi.stubEnv("VITE_OCD", "1");
    selectAccount(
      tradingState({
        accounts: [
          {
            ...CTRADER,
            status: "unlinked",
            statusReason: "cTrader is not linked",
          } as never,
        ],
      }),
    );
    stubFetch();
    renderOrderPanel({ symbol: "EURUSD" });
    expect(await screen.findByText(/cTrader is not linked/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Buy .* EURUSD/i })).toBeDisabled();
  });

  it("refreshes the broker store right after an order succeeds", async () => {
    vi.stubEnv("VITE_OCD", "1");
    selectAccount(tradingState());
    stubFetch({
      orderResponse: {
        status: 200,
        body: { order: { order_id: "o1", status: "filled" } },
      },
    });
    const resync = vi.spyOn(tradingStore, "resync").mockResolvedValue(undefined);
    const user = userEvent.setup();
    renderOrderPanel({ symbol: "EURUSD" });
    await user.click(screen.getByRole("button", { name: /Buy .* EURUSD/i }));
    await waitFor(() => expect(resync).toHaveBeenCalled());
  });
});
});

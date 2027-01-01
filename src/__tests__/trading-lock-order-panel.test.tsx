import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { tradingStore, type TradingState } from "@/lib/trading-store";
import { OrderPanel } from "@/pages/trading/OrderPanel";
import { ChartToolbar, type ChartToolbarProps } from "@/pages/trading/ChartToolbar";
import { TopBar } from "@/pages/trading/TopBar";
import { setAuth } from "@/ocd/auth";

const TICK = { bid: 1.1, ask: 1.1002, timestamp: 1 };

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function tradingState(): TradingState {
  return {
    accounts: [
      {
        id: "ctrader-1",
        label: "cTrader demo",
        platform: "ctrader",
        mode: "demo",
        groupName: "",
        tags: [],
        tradingEnabled: true,
      },
    ],
    selected: ["ctrader-1"],
    positions: {},
    orders: {},
    balances: {},
    managed: {},
    connected: true,
    lastSync: 1,
    error: null,
  } as TradingState;
}

function installServer() {
  const server = { unlocked: true, killSwitch: false, lockCalls: 0, killCalls: 0 };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const method = init.method ?? "GET";
      const body =
        typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
      if (url.endsWith("/api/me")) return json({ ok: true, auth: "session", user_id: 1 });
      if (url.endsWith("/api/trading/state")) {
        return json({
          pinSet: true,
          unlocked: server.unlocked,
          killSwitch: server.killSwitch,
          idleSecs: 900,
        });
      }
      if (url.endsWith("/api/trading/unlock") && method === "POST") {
        if (body.pin !== "123456") {
          return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 403);
        }
        server.unlocked = true;
        server.killSwitch = false;
        return json({ ok: true, idleSecs: 900 });
      }
      if (url.endsWith("/api/trading/lock") && method === "POST") {
        server.lockCalls += 1;
        server.unlocked = false;
        return json({ ok: true });
      }
      if (url.endsWith("/api/trading/kill") && method === "POST") {
        server.killCalls += 1;
        server.killSwitch = true;
        server.unlocked = false;
        return json({ ok: true });
      }
      if (url.endsWith("/api/accounts")) return json([]);
      return json({ error: { message: "not found" } }, 404);
    }),
  );
  return server;
}

function renderOrderPanel() {
  vi.spyOn(tradingStore, "getState").mockReturnValue(tradingState());
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <OrderPanel symbol="EURUSD" tick={TICK} accountId="ctrader-1" accountBalance={10_000} />
    </QueryClientProvider>,
  );
}

function toolbarProps(): ChartToolbarProps {
  return {
    selectedSymbol: "EURUSD",
    symbols: [{ name: "EURUSD", displayName: "Euro / Dollar" }],
    onSymbolChange: () => undefined,
    timeframe: "15m",
    onTimeframeChange: () => undefined,
    activeIndicators: [],
    onToggleIndicator: () => undefined,
    onRemoveIndicator: () => undefined,
    onUpdateIndicatorParams: () => undefined,
    onUpdateIndicatorPane: () => undefined,
    showIndicatorMenu: false,
    onToggleIndicatorMenu: () => undefined,
    drawingTool: "none",
    onDrawingTool: () => undefined,
    drawings: [],
    onClearDrawings: () => undefined,
    rightPanel: "order",
    onRightPanel: () => undefined,
    showRightPanel: true,
    onToggleRightPanel: () => undefined,
  };
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
  localStorage.clear();
  setAuth(null);
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  setAuth(null);
  localStorage.clear();
});

describe("trading lock in the order panel (75.2)", () => {
  it("renders three distinct glyphs, labels and colours", async () => {
    const server = installServer();
    server.unlocked = false;
    const locked = renderOrderPanel();
    const lockedButton = await within(locked.container).findByRole("button", {
      name: "Trading locked",
    });
    expect(lockedButton.getAttribute("data-glyph")).toBe("lock");
    expect(lockedButton.getAttribute("title")).toBe("Trading locked");
    expect(lockedButton.className).toContain("text-muted-foreground");
    locked.unmount();

    server.unlocked = true;
    const unlocked = renderOrderPanel();
    const unlockedButton = await within(unlocked.container).findByRole("button", {
      name: "Trading unlocked",
    });
    expect(unlockedButton.getAttribute("data-glyph")).toBe("lock-open");
    expect(unlockedButton.className).toContain("text-primary");
    unlocked.unmount();

    server.unlocked = false;
    server.killSwitch = true;
    renderOrderPanel();
    const killed = await screen.findByRole("button", { name: "Kill switch on" });
    expect(killed.getAttribute("data-glyph")).toBe("octagon-x");
    expect(killed.className).toContain("text-destructive");
  });

  it("opens the PIN dialog from the locked glyph and unlocks trading", async () => {
    const server = installServer();
    server.unlocked = false;
    const user = userEvent.setup();
    renderOrderPanel();
    const form = screen.getByTestId("order-form");
    const button = await within(form).findByRole("button", { name: "Trading locked" });
    await user.click(button);
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("PIN"), "123456");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    await waitFor(() =>
      expect(within(form).getByRole("button", { name: "Trading unlocked" })).toBeTruthy(),
    );
    expect(server.unlocked).toBe(true);
  });

  it("opens the menu from the unlocked glyph: Lock now and Kill switch", async () => {
    const server = installServer();
    const user = userEvent.setup();
    renderOrderPanel();
    const form = screen.getByTestId("order-form");
    await user.click(await within(form).findByRole("button", { name: "Trading unlocked" }));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getByRole("menuitem", { name: "Lock now" })).toBeTruthy();
    expect(within(menu).getByRole("menuitem", { name: "Kill switch" })).toBeTruthy();
    await user.click(within(menu).getByRole("menuitem", { name: "Lock now" }));
    await waitFor(() => expect(server.lockCalls).toBe(1));
    expect(await within(form).findByRole("button", { name: "Trading locked" })).toBeTruthy();

    server.unlocked = true;
    await user.click(within(form).getByRole("button", { name: "Trading locked" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("PIN"), "123456");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    await waitFor(() =>
      expect(within(form).getByRole("button", { name: "Trading unlocked" })).toBeTruthy(),
    );
    await user.click(within(form).getByRole("button", { name: "Trading unlocked" }));
    const secondMenu = await screen.findByRole("menu");
    await user.click(within(secondMenu).getByRole("menuitem", { name: "Kill switch" }));
    await waitFor(() => expect(server.killCalls).toBe(1));
    expect(await within(form).findByRole("button", { name: "Kill switch on" })).toBeTruthy();
  });

  it("recovers from the kill switch with the PIN in the same menu", async () => {
    const server = installServer();
    server.unlocked = false;
    server.killSwitch = true;
    const user = userEvent.setup();
    renderOrderPanel();
    const form = screen.getByTestId("order-form");
    await user.click(await within(form).findByRole("button", { name: "Kill switch on" }));
    const menu = await screen.findByRole("menu");
    await user.click(within(menu).getByRole("menuitem", { name: "Unlock with PIN" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("PIN"), "123456");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    await waitFor(() =>
      expect(within(form).getByRole("button", { name: "Trading unlocked" })).toBeTruthy(),
    );
    expect(server.killSwitch).toBe(false);
  });

  it("keeps lock text out of the top bar and shows the lock and kill glyph there", async () => {
    const server = installServer();
    const view = render(
      <TopBar modeSwitcher={null}>
        <ChartToolbar {...toolbarProps()} />
      </TopBar>,
    );
    const glyph = await view.findByRole("button", { name: "Trading unlocked" });
    expect(glyph.getAttribute("data-glyph")).toBe("lock-open");
    expect(glyph.textContent?.trim()).toBe("");
    expect(screen.queryByText(/Trading (un)?locked/)).toBeNull();
    expect(document.querySelector('[data-testid="terminal-toolbar"]')).toBeNull();
    expect(screen.queryByRole("button", { name: "Kill switch on" })).toBeNull();
    view.unmount();

    server.killSwitch = true;
    server.unlocked = false;
    const killed = render(
      <TopBar modeSwitcher={null}>
        <ChartToolbar {...toolbarProps()} />
      </TopBar>,
    );
    const killGlyph = await killed.findByRole("button", { name: "Kill switch on" });
    expect(killGlyph.className).toContain("text-destructive");
    expect(killGlyph.getAttribute("data-glyph")).toBe("octagon-x");
    const user = userEvent.setup();
    await user.click(killGlyph);
    const menu = await screen.findByRole("menu");
    expect(within(menu).getByRole("menuitem", { name: "Unlock with PIN" })).toBeTruthy();
  });
});

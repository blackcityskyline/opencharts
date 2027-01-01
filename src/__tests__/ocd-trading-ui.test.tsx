import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TradingGuard } from "@/ocd/TradingGuard";

/**
 * The guard against a fake server: the same JSON shapes ocd answers with, no
 * network. The password is never echoed in a response, so a failure to hide it
 * in the list would show up as the plaintext in the DOM.
 */

interface FakeAccount {
  id: string;
  label: string;
  platform: string;
  mode: string;
  hasSecret: boolean;
  tradingEnabled: boolean;
  connected?: boolean;
  environment?: string;
  login?: string;
  expiresAt?: number;
  lastOk?: number;
  proxyId?: string | null;
  fallbackDirect?: boolean;
  proxyName?: string;
  proxyUsed?: string | null;
}

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer() {
  const server = {
    pinSet: true,
    pin: "123456",
    unlocked: false,
    killSwitch: false,
    accounts: [] as FakeAccount[],
    proxies: [] as { id: string; name: string; kind: string }[],
    tokens: [] as Record<string, unknown>[],
    stopAll: 0,
    bodies: [] as string[],
    // 69.9: the account screen reads this; revoking removes the row.
    sessions: [
      { id: "s-this", created: 1_765_000_000, expires: 1_767_000_000, current: true },
      { id: "s-other", created: 1_765_500_000, expires: 1_767_500_000, current: false },
    ] as { id: string; created: number; expires: number; current: boolean }[],
    // What `POST /api/accounts/:id/test` answers (docs/ROADMAP.md → 50.2).
    testResult: {
      ok: true,
      accounts: [
        { ctidTraderAccountId: 4242, isLive: false, traderLogin: 1001, brokerTitleShort: "Pepperstone" },
        { ctidTraderAccountId: 4343, isLive: true, traderLogin: 1002, brokerTitleShort: "Pepperstone" },
      ],
    } as { ok: boolean; error?: string; accounts?: unknown[] },
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    const text = typeof init.body === "string" ? init.body : "";
    server.bodies.push(text);
    const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};

    if (url.endsWith("/api/trading/state")) {
      return json({
        pinSet: server.pinSet,
        unlocked: server.unlocked,
        killSwitch: server.killSwitch,
        idleSecs: 900,
      });
    }
    if (url.endsWith("/api/trading/unlock")) {
      if (body.pin !== server.pin) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 403);
      }
      server.unlocked = true;
      return json({ ok: true, idleSecs: 900 });
    }
    if (url.endsWith("/api/trading/kill")) {
      server.killSwitch = true;
      server.unlocked = false;
      return json({ ok: true });
    }
    if (url.endsWith("/api/trading/agents/stop-all") && method === "POST") {
      server.stopAll += 1;
      server.tokens = server.tokens.map((token) => ({
        ...token,
        modes: ((token.modes as Array<Record<string, unknown>> | undefined) ?? []).map((mode) => ({
          ...mode,
          mode: "none",
          uiMoney: false,
        })),
      }));
      return json({ ok: true });
    }
    if (url.endsWith("/api/account") && method === "GET") {
      return json({ name: "owner", user_id: 1, sessions: server.sessions });
    }
    const session = url.match(/\/api\/sessions\/([^/]+)$/);
    if (session && method === "DELETE") {
      server.sessions = server.sessions.filter((row) => row.id !== session[1]);
      return new Response(null, { status: 204 });
    }
    if (url.endsWith("/api/account/password") && method === "POST") {
      if (body.currentPassword !== "secret") {
        return json({ error: { code: "wrong_password", message: "wrong current password" } }, 403);
      }
      if (String(body.newPassword).length < 8) {
        return json({ error: { message: "the password must be at least 8 characters" } }, 400);
      }
      // Every other session ends at once (the server does this).
      server.sessions = server.sessions.filter((row) => row.current);
      return json({ ok: true });
    }
    if (url.endsWith("/api/proxies") && method === "GET") return json(server.proxies);
    if (url.endsWith("/api/accounts") && method === "POST") {
      const credential = body.credential as Record<string, string> | string | undefined;
      const account: FakeAccount = {
        id: `a${server.accounts.length + 1}`,
        label: String(body.label),
        platform: String(body.platform),
        mode: String(body.mode),
        hasSecret: Boolean(credential),
        tradingEnabled: false,
      };
      if (typeof credential === "object" && credential) {
        account.connected = true;
        account.environment = credential.environment;
        account.login = credential.login;
        account.lastOk = 1_765_000_000;
      }
      server.accounts.push(account);
      return json(account);
    }
    if (url.includes("/api/oauth/ctrader/start")) {
      return json({
        url: "https://id.ctrader.com/my/settings/openapi/grantingaccess/?client_id=app-1&state=s1",
        redirectUri: "https://ocd.test/api/oauth/ctrader/callback",
        scope: "accounts",
      });
    }
    if (url.endsWith("/test") && method === "POST") return json(server.testResult);
    const patched = url.match(/\/api\/accounts\/([^/]+)$/);
    if (patched && method === "PATCH") {
      const account = server.accounts.find((row) => row.id === patched[1]);
      if (!account) return json({ error: { message: "no such account" } }, 404);
      if (typeof body.label === "string") account.label = body.label;
      if (typeof body.login === "string") account.login = body.login;
      // 66.5: a live route change needs the PIN; the server owns that rule.
      if (typeof body.proxyId === "string") {
        if (account.mode === "live" && !body.pin) {
          return json(
            { error: { code: "pin_required", message: "a live account's route needs the PIN" } },
            403,
          );
        }
        account.proxyId = body.proxyId;
        account.fallbackDirect = body.fallbackDirect === true;
        const chosen = server.proxies.find((proxy) => proxy.id === body.proxyId);
        account.proxyName = chosen
          ? `${chosen.name} (${chosen.kind})`
          : body.proxyId === "direct"
            ? "Direct"
            : "Global default";
        account.proxyUsed = chosen ? chosen.id : null;
      }
      if (body.credential) {
        account.hasSecret = true;
        account.connected = true;
      }
      return json(account);
    }
    if (patched && method === "DELETE") {
      server.accounts = server.accounts.filter((row) => row.id !== patched[1]);
      return json({ ok: true });
    }
    if (url.endsWith("/api/accounts")) return json(server.accounts);
    const revokedToken = url.match(/\/api\/api-tokens\/([^/]+)$/);
    if (revokedToken && method === "DELETE") {
      server.tokens = server.tokens.filter((token) => token.id !== revokedToken[1]);
      return json({ ok: true });
    }
    const uiMoney = url.match(/\/api\/trading\/agents\/([^/]+)\/ui-money$/);
    if (uiMoney && method === "POST") {
      const token = server.tokens.find((row) => row.id === uiMoney[1]);
      const modes = (token?.modes as { accountId: string; mode: string; uiMoney?: boolean }[]) ?? [];
      const mode = modes.find((row) => row.accountId === body.accountId);
      if (!token || !mode) return json({ error: { message: "no mode" } }, 400);
      mode.uiMoney = Boolean(body.enabled);
      return json({ accountId: mode.accountId, uiMoney: mode.uiMoney });
    }
    if (url.endsWith("/api/api-tokens") && method === "POST") {
      const accounts = (body.allowedAccounts as string[] | undefined) ?? [];
      const mode = body.mode as string | undefined;
      const token = {
        id: `ag-${server.tokens.length + 2}`,
        label: body.label,
        prefix: "ocd_new1",
        scopes: body.scopes,
        maxLots: body.maxLots ?? null,
        symbols: body.symbols ?? [],
        kind: body.kind ?? "assistant",
        allowedAccounts: accounts,
        rateLimitPerMinute: body.rateLimitPerMinute ?? 0,
        dailyQuota: body.dailyQuota ?? 0,
        callsToday: 0,
        recentCalls: [],
        modes:
          mode && mode !== "none"
            ? accounts.map((account) => ({ accountId: account, mode, uiMoney: false }))
            : [],
      };
      server.tokens.push(token);
      return json({ token: "ocd_shown_once_1234", tokenInfo: token });
    }
    if (url.endsWith("/api/api-tokens")) return json(server.tokens);
    return json({ error: { message: "not found" } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  return server;
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

describe("the trading guard", () => {
  it("shows the locked state in the header and unlocks with the PIN", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await user.click(await screen.findByRole("button", { name: "Trading locked" }));
    expect(screen.getByRole("dialog")).toBeTruthy();
    await user.type(screen.getByLabelText("PIN"), "123456");
    await user.click(screen.getByRole("button", { name: "Unlock" }));

    await screen.findByRole("button", { name: "Trading unlocked" });
    expect(server.unlocked).toBe(true);
  });

  it("the account tab lists sessions, revokes one and changes the password", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(await screen.findByRole("button", { name: "Profile and security" }));

    await screen.findByText("owner");
    expect(screen.getByText("This device", { exact: false })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Revoke" }));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Revoke" })).toBeNull());

    await user.type(screen.getByLabelText("Current password"), "secret");
    await user.type(screen.getByLabelText("New password"), "newsecret");
    await user.click(screen.getByRole("button", { name: "Change" }));
    await waitFor(() =>
      expect(server.bodies.some((body) => body.includes("newsecret"))).toBe(true),
    );

    // A wrong current password is refused and shown, not swallowed.
    await user.type(screen.getByLabelText("Current password"), "wrong");
    await user.type(screen.getByLabelText("New password"), "newsecret2");
    await user.click(screen.getByRole("button", { name: "Change" }));
    await screen.findByText("wrong current password");
  });

  it("stops everything with the kill switch, without asking for the PIN", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Kill switch" }));

    await screen.findByRole("button", { name: "Kill switch on" });
    expect(server.killSwitch).toBe(true);
    // No PIN dialog was opened and the unlock endpoint was never called.
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(server.bodies.some((body) => body.includes("pin"))).toBe(false);
  });

  it("adds an account and hides the password field after saving it", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(await screen.findByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "FTMO 100k");
    // Not ctrader: that platform has its own form (50.2), this test is the
    // generic account CRUD.
    await user.selectOptions(screen.getByLabelText("Platform"), "tradelocker");
    await user.type(screen.getByLabelText("Password"), "hunter2-secret");
    await user.click(screen.getByRole("button", { name: "Save account" }));

    await screen.findByText("FTMO 100k");
    // The form is gone, so the password input is too, and the value is not
    // anywhere in the rendered output.
    expect(screen.queryByLabelText("Password")).toBeNull();
    expect(document.body.textContent).not.toContain("hunter2-secret");
    const [saved] = server.accounts;
    expect(saved?.hasSecret).toBe(true);
    expect(saved?.platform).toBe("tradelocker");
    // The only body that ever carried the password is the create request.
    expect(server.bodies.filter((body) => body.includes("hunter2-secret"))).toHaveLength(1);
  });

  it("warns about a route change and asks for the PIN on a live account", async () => {
    const server = installServer();
    server.proxies.push({ id: "p1", name: "box", kind: "socks5h" });
    server.accounts.push({
      id: "a-live",
      label: "Live",
      platform: "ctrader",
      mode: "live",
      hasSecret: true,
      tradingEnabled: false,
      proxyName: "Global default — box (socks5h)",
      proxyUsed: "p1",
      fallbackDirect: false,
    });
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await screen.findByText(/Global default — box \(socks5h\)/);
    // The plain-words warning sits with the editor, not in a doc only.
    expect(screen.getByText(/does not check or decide that/)).toBeTruthy();

    await user.selectOptions(screen.getByLabelText("Route for Live"), "direct");
    await user.click(screen.getByRole("button", { name: "Save route" }));
    await screen.findByText("a live account's route needs the PIN");
    // The refused change was not written.
    expect(server.accounts[0]?.proxyName).toContain("Global default");

    await user.type(screen.getByLabelText("PIN for Live"), "123456");
    await user.click(screen.getByRole("button", { name: "Save route" }));
    await screen.findByText(/route: Direct/);
  });

  it("renders nothing outside an ocd build", () => {
    vi.stubEnv("VITE_OCD", "0");
    const { container } = render(<TradingGuard baseUrl="http://ocd.test" />);
    expect(container.firstChild).toBeNull();
  });
});

describe("the agents tab (51.5)", () => {
  it("lists an agent with its kind, quota and last call, and revokes it", async () => {
    const server = installServer();
    server.tokens = [
      {
        id: "ag-1",
        label: "Claude",
        prefix: "ocd_ab12",
        scopes: ["read"],
        maxLots: null,
        symbols: [],
        createdAt: 1_765_000_000,
        lastUsedAt: 1_765_000_000,
        kind: "assistant",
        allowedAccounts: ["a-1"],
        rateLimitPerMinute: 30,
        dailyQuota: 5,
        callsToday: 2,
        recentCalls: [{ ts: 1_765_000_000, tool: "sessions_list", result: "ok" }],
      },
    ];
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(screen.getByRole("button", { name: "Tokens" }));

    await screen.findByText("Claude");
    expect(screen.getByText("assistant")).toBeTruthy();
    expect(screen.getByText("a-1")).toBeTruthy();
    expect(screen.getByText("2 / 5 calls today")).toBeTruthy();
    expect(screen.getByText("30/min")).toBeTruthy();
    expect(screen.getByText("last: sessions_list (ok)")).toBeTruthy();

    // One click asks, the second revokes: the credential is not recoverable.
    await user.click(screen.getByRole("button", { name: "Revoke" }));
    expect(server.tokens).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Confirm revoke" }));
    await waitFor(() => expect(server.tokens).toHaveLength(0));
  });
});

describe("agent quotas and stop-all (64.4)", () => {
  it("shows the used share and stops every agent from the visible button", async () => {
    const server = installServer();
    server.tokens = [
      {
        id: "ag-1",
        label: "Claude",
        prefix: "ocd_ab12",
        scopes: ["read", "trade"],
        maxLots: 0.5,
        symbols: ["EURUSD"],
        createdAt: 1_765_000_000,
        lastUsedAt: 1_765_000_000,
        kind: "assistant",
        allowedAccounts: ["paper-1"],
        rateLimitPerMinute: 30,
        dailyQuota: 5,
        callsToday: 2,
        recentCalls: [],
        modes: [{ accountId: "paper-1", mode: "auto", uiMoney: true }],
      },
    ];
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(screen.getByRole("button", { name: "Tokens" }));
    await screen.findByText("Claude");
    expect(screen.getByText("40% used")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Stop all agents" }));
    await waitFor(() => expect(server.stopAll).toBe(1));
    expect(await screen.findByText("paper-1: none")).toBeTruthy();
  });
});

describe("the connection page (51.8)", () => {
  it("shows the MCP URL and creates a token with a mode and caps", async () => {
    const server = installServer();
    server.unlocked = true;
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading unlocked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(screen.getByRole("button", { name: "Tokens" }));

    expect(screen.getByText("http://ocd.test/mcp")).toBeTruthy();
    await user.click(screen.getByText("Client snippets"));
    expect(screen.getByText(/claude mcp add --transport http opencharts/)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Create token" }));
    await user.type(screen.getByLabelText("Label"), "Claude");
    await user.click(screen.getByRole("checkbox", { name: "trade" }));
    await user.type(screen.getByLabelText("Allowed accounts"), "paper-1");
    await user.selectOptions(screen.getByLabelText("Mode"), "auto");
    await user.type(screen.getByLabelText("Max open lots"), "1");
    await user.type(screen.getByLabelText("Max loss / day"), "50");
    await user.type(screen.getByLabelText("Orders / hour"), "5");
    await user.click(screen.getByRole("button", { name: "Create token", hidden: false }));

    await screen.findByText(/Copy this token now/);
    expect(screen.getByText("ocd_shown_once_1234")).toBeTruthy();
    const sent = server.bodies
      .map((raw) => {
        try {
          return JSON.parse(raw) as Record<string, unknown>;
        } catch {
          return {};
        }
      })
      .find((entry) => entry.label === "Claude");
    expect(sent).toMatchObject({
      mode: "auto",
      allowedAccounts: ["paper-1"],
      maxOpenLots: 1,
      maxLossPerDay: 50,
      maxOrdersPerHour: 5,
    });
    expect(await screen.findByText("paper-1: auto")).toBeTruthy();

    // 51.9: the owner's money-command switch, per account row.
    await user.click(screen.getByRole("button", { name: "paper-1: auto" }));
    expect(await screen.findByText("paper-1: auto · ui money on")).toBeTruthy();
    expect(
      server.bodies.map((raw) => raw && JSON.parse(raw)).find((entry) => entry?.accountId === "paper-1"),
    ).toMatchObject({ accountId: "paper-1", enabled: true });
  });
});

describe("the cTrader account form (50.2)", () => {
  async function openForm(user: ReturnType<typeof userEvent.setup>) {
    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(await screen.findByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "Pepperstone demo");
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");
  }

  it("tests the pair, lists the accounts and saves the pick", async () => {
    const server = installServer();
    const user = userEvent.setup();
    const secret = "cli-SECRET-never-shown-31";
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await openForm(user);
    await user.type(screen.getByLabelText("Client ID"), "app-1");
    await user.type(screen.getByLabelText("Secret"), secret);
    await user.type(screen.getByLabelText("Access token"), "tok-SECRET-42");
    await user.click(screen.getByRole("button", { name: "Test" }));

    // The fake's accounts are listed to pick from, demo first and live too.
    await screen.findByText(/1001 · Pepperstone · demo/);
    expect(screen.getByText(/1002 · Pepperstone · live/)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Save account" }));
    await screen.findByText("Pepperstone demo");
    expect(screen.queryByLabelText("Secret")).toBeNull();
    expect(document.body.textContent).not.toContain(secret);

    expect(server.accounts).toHaveLength(1);
    expect(server.accounts[0]?.login).toBe("1001");
    expect(server.accounts[0]?.connected).toBe(true);
    // The secret crossed the wire once, in the draft create; the save is a pick.
    expect(server.bodies.filter((body) => body.includes(secret))).toHaveLength(1);
  });

  it("shows a failed test without the credential and leaves no draft", async () => {
    const server = installServer();
    const user = userEvent.setup();
    const secret = "cli-SECRET-never-shown-77";
    server.testResult = { ok: false, error: "cTrader refused: CH_CLIENT_AUTH_FAILURE" };
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await openForm(user);
    await user.type(screen.getByLabelText("Client ID"), "app-1");
    await user.type(screen.getByLabelText("Secret"), secret);
    await user.type(screen.getByLabelText("Access token"), "tok-1");
    await user.click(screen.getByRole("button", { name: "Test" }));

    await screen.findByText("cTrader refused: CH_CLIENT_AUTH_FAILURE");
    expect(document.body.textContent).not.toContain(secret);

    // Cancel deletes the draft the test created.
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(server.accounts).toHaveLength(0));
  });

  it("deletes an abandoned test draft on unmount but keeps a saved account", async () => {
    const server = installServer();
    const user = userEvent.setup();
    const view = render(<TradingGuard baseUrl="http://ocd.test" />);
    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(await screen.findByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "Draft");
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");
    await user.type(screen.getByLabelText("Client ID"), "app-1");
    await user.click(screen.getByRole("button", { name: "Test" }));
    await screen.findByText(/2 accounts visible/);
    expect(server.accounts).toHaveLength(1);

    view.unmount();
    await waitFor(() => expect(server.accounts).toHaveLength(0));

    const second = render(<TradingGuard baseUrl="http://ocd.test" />);
    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(await screen.findByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "Saved");
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");
    await user.type(screen.getByLabelText("Client ID"), "app-2");
    await user.click(screen.getByRole("button", { name: "Test" }));
    await screen.findByText(/2 accounts visible/);
    await user.click(screen.getByRole("button", { name: "Save account" }));
    await screen.findByText("Saved");
    expect(server.accounts).toHaveLength(1);

    second.unmount();
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(server.accounts).toHaveLength(1);
  });

  it("connects through cTrader instead of a pasted token", async () => {
    const server = installServer();
    const user = userEvent.setup();
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    server.accounts = [
      {
        id: "a1",
        label: "Pepperstone",
        platform: "ctrader",
        mode: "demo",
        hasSecret: true,
        tradingEnabled: false,
        connected: true,
        environment: "demo",
        login: "1001",
      },
    ];
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await screen.findByText("Pepperstone");
    await user.click(screen.getByRole("button", { name: "Reconnect" }));
    await user.click(screen.getByRole("button", { name: "Connect with cTrader" }));

    await waitFor(() => expect(opened).toHaveBeenCalledTimes(1));
    expect(String(opened.mock.calls[0]?.[0])).toContain("id.ctrader.com");
    // The owner can copy the exact URI his application must register.
    await screen.findByText(/Add this redirect URI at openapi.ctrader.com/);
    expect(screen.getByText(/api\/oauth\/ctrader\/callback/)).toBeTruthy();
  });

  it("shows status, environment, login and expiry on the card, and reconnects", async () => {
    const server = installServer();
    const user = userEvent.setup();
    const expiresAt = Math.floor(Date.parse("2030-01-01T00:00:00Z") / 1000);
    server.accounts = [
      {
        id: "a1",
        label: "Pepperstone",
        platform: "ctrader",
        mode: "demo",
        hasSecret: true,
        tradingEnabled: false,
        connected: true,
        environment: "demo",
        login: "1001",
        expiresAt,
        lastOk: 1_765_000_000,
      },
    ];
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await screen.findByText("Pepperstone");
    expect(screen.getByText("connected")).toBeTruthy();
    expect(screen.getByText(/login 1001/)).toBeTruthy();
    expect(screen.getByText(/expires 2030-01-01/)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Reconnect" }));
    const clientId = screen.getByLabelText("Client ID") as HTMLInputElement;
    expect(clientId.value).toBe("");
    expect(screen.getByRole("button", { name: "Replace key" })).toBeTruthy();
  });
});

describe("the settings dialog stays reachable", () => {
  it("names the plaintext gateway network setting and wss", async () => {
    installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    expect(
      await screen.findByText(/OCD_GATEWAY_PLAIN_NETS.*OCD_OPEN_NETS.*wss:\/\/ needs neither/),
    ).toBeTruthy();
  });

  it("opens from the header and closes again", async () => {
    installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

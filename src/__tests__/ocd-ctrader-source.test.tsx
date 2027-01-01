import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TradingGuard } from "@/ocd/TradingGuard";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer() {
  const accounts: Array<Record<string, unknown>> = [];
  const server = {
    accounts,
    bodies: [] as Array<Record<string, unknown>>,
    sources: [
      {
        id: "src-ct",
        kind: "ctrader",
        label: "cTrader data",
        environment: "demo",
        enabled: true,
        status: "ok",
        statusDetail: "",
        hasSecret: true,
        updatedAt: 1,
        symbols: [],
        fallbackDirect: false,
        proxyName: "Global default",
        proxyUsed: null,
      },
    ],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const method = init.method ?? "GET";
      const text = typeof init.body === "string" ? init.body : "";
      const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
      if (text) server.bodies.push(body);
      if (url.endsWith("/api/me")) return json({ ok: true, auth: "session", user_id: 1 });
      if (url.endsWith("/api/trading/state")) {
        return json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 });
      }
      if (url.endsWith("/api/sources") && method === "GET") return json(server.sources);
      if (url.endsWith("/api/proxies") && method === "GET") return json([]);
      if (url.endsWith("/api/accounts") && method === "GET") return json(server.accounts);
      if (url.endsWith("/api/accounts") && method === "POST") {
        const account: Record<string, unknown> = {
          id: `a${server.accounts.length + 1}`,
          label: body.label,
          platform: body.platform,
          mode: body.mode,
          hasSecret: false,
          tradingEnabled: false,
          credentialSource: body.credentialSource,
          connected: true,
          environment: body.mode,
          login: body.login ?? null,
        };
        server.accounts.push(account);
        return json(account);
      }
      const test = url.match(/\/api\/accounts\/([^/]+)\/test$/);
      if (test && method === "POST") {
        return json({
          ok: true,
          accounts: [
            {
              ctidTraderAccountId: 4242,
              isLive: false,
              traderLogin: 1001,
              brokerTitleShort: "Pepperstone",
            },
          ],
        });
      }
      const one = url.match(/\/api\/accounts\/([^/]+)$/);
      if (one && method === "PATCH") {
        const account = server.accounts.find((row) => row.id === one[1]);
        if (!account) return json({ error: { message: "no such account" } }, 404);
        if (typeof body.login === "string") account.login = body.login;
        if (typeof body.label === "string") account.label = body.label;
        return json(account);
      }
      if (one && method === "DELETE") {
        const index = server.accounts.findIndex((row) => row.id === one[1]);
        if (index >= 0) server.accounts.splice(index, 1);
        return json({ ok: true });
      }
      return json({ error: { message: "not found" } }, 404);
    }),
  );
  return server;
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

describe("cTrader account from the data source (73.18)", () => {
  it("links the account without asking for the four fields", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await user.click(await screen.findByRole("button", { name: "Trading locked" }));
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(screen.getByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "Pepperstone demo");
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");

    const useSource = await screen.findByRole("button", {
      name: "Use the cTrader data source",
    });
    await user.click(useSource);
    expect(screen.queryByLabelText("Client ID")).toBeNull();
    expect(screen.queryByLabelText("Secret")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Test" }));
    await screen.findByText(/1001 · Pepperstone · demo/);
    await user.click(screen.getByRole("button", { name: "Save account" }));

    await screen.findByText("Pepperstone demo");
    expect(screen.getByText(/uses the data source credential/)).toBeTruthy();
    expect(server.accounts[0]?.credentialSource).toBe("src-ct");
    expect(server.accounts[0]?.login).toBe("1001");
    expect(server.bodies.some((body) => "credential" in body)).toBe(false);
    expect(server.bodies.some((body) => body.credentialSource === "src-ct")).toBe(true);
  });
});


describe("cTrader source environment match (73.18)", () => {
  it("shows the link button only for a connected source of the chosen environment", async () => {
    const server = installServer();
    server.sources = [{ ...server.sources[0]!, environment: "live", label: "cTrader live" }];
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);
    await user.click(await screen.findByRole("button", { name: "Trading locked" }));
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await screen.findByRole("dialog", { name: "Settings" });
    await user.click(screen.getByRole("button", { name: "Add account" }));
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");
    await waitFor(() => expect(server.sources).toHaveLength(1));
    expect(screen.queryByRole("button", { name: "Use the cTrader data source" })).toBeNull();

    await user.selectOptions(screen.getByLabelText("Environment"), "live");
    expect(
      await screen.findByRole("button", { name: "Use the cTrader data source" }),
    ).toBeTruthy();
  });
});

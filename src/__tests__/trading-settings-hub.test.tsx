import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TradingGuard } from "@/ocd/TradingGuard";
import { setAuth } from "@/ocd/auth";

const OPEN_MESSAGE = "You are on an open network, security settings need a password session";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer(options: { auth?: "network" | "session"; accountForbidden?: boolean } = {}) {
  const server = {
    auth: options.auth ?? ("session" as "network" | "session"),
    accountForbidden: options.accountForbidden ?? false,
    pinSet: true,
    pin: "123456",
    unlocked: false,
    live: false,
    logouts: 0,
    confirms: [] as string[],
    drafts: [
      {
        id: "d1",
        accountId: "live-1",
        accountLabel: "Live",
        origin: "agent:t1",
        symbol: "EURUSD",
        side: "Buy",
        kind: "Market",
        lots: 0.1,
        price: 1.1,
        stop: 1.09,
        take: 1.12,
        note: "break of the box",
        riskMoney: 12.5,
        riskPercent: 1.25,
        createdAt: 1_766_000_000,
        expiresAt: Math.floor(Date.now() / 1000) + 900,
      },
    ],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const method = init.method ?? "GET";
      const body = init.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      if (url.endsWith("/api/me")) {
        return json({ ok: true, auth: server.auth, user_id: 1 });
      }
      if (url.endsWith("/api/logout") && method === "POST") {
        server.logouts += 1;
        server.auth = "network";
        return new Response(null, { status: 204 });
      }
      if (url.endsWith("/api/trading/state")) {
        return json({ pinSet: server.pinSet, unlocked: server.unlocked, killSwitch: false, idleSecs: 900 });
      }
      if (url.endsWith("/api/trading/unlock")) {
        if (body.pin !== server.pin) {
          return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 403);
        }
        server.unlocked = true;
        return json({ ok: true, idleSecs: 900 });
      }
      if (url.endsWith("/api/trading/pin")) {
        server.pin = String(body.pin);
        server.pinSet = true;
        return json({ ok: true });
      }
      if (url.endsWith("/api/account") && method === "GET") {
        if (server.accountForbidden || server.auth !== "session") {
          server.auth = "network";
          return json(
            {
              error: {
                code: "session_required",
                message: "only a password session may manage the account",
              },
            },
            403,
          );
        }
        return json({ name: "owner", user_id: 1, sessions: [] });
      }
      if (url.endsWith("/api/accounts") && method === "GET") return json([]);
      if (url.endsWith("/api/proxies") && method === "GET") return json([]);
      if (url.endsWith("/api/api-tokens") && method === "GET") return json([]);
      if (url.endsWith("/api/trading/drafts") && method === "GET") {
        return json({ drafts: server.drafts });
      }
      const action = url.match(/\/api\/trading\/drafts\/([^/]+)\/(confirm|reject)$/);
      if (action && method === "POST") {
        if (server.live && !server.unlocked) {
          return json({ error: { code: "locked", message: "trading is locked" } }, 403);
        }
        server.confirms.push(action[1]!);
        server.drafts = [];
        return json({ executed: true, accountId: "live-1", order: {} });
      }
      return json({ error: { message: "not found" } }, 404);
    }),
  );
  return server;
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
  setAuth(null);
  localStorage.clear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  setAuth(null);
  localStorage.clear();
});

async function openSettings() {
  const user = userEvent.setup();
  render(<TradingGuard baseUrl="http://ocd.test" />);
  await user.click(await screen.findByRole("button", { name: "Trading settings" }));
  await screen.findByRole("dialog", { name: "Settings" });
  return user;
}

describe("trading settings in the hub (74.3)", () => {
  it("reaches every old trading tab as a hub section", async () => {
    installServer();
    const user = await openSettings();
    for (const section of [
      "Profile and security",
      "Trading accounts",
      "Tokens",
      "Drafts",
      "Scripts",
    ]) {
      await user.click(screen.getByRole("button", { name: section }));
      expect(screen.getByRole("heading", { name: section })).toBeTruthy();
    }
  });

  it("puts sign-out and the open-network notice only at the top of Profile and security", async () => {
    const server = installServer({ auth: "session" });
    const user = await openSettings();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Profile and security" }));
    await user.click(screen.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(server.logouts).toBe(1));
    expect(await screen.findByText(OPEN_MESSAGE)).toBeTruthy();
  });

  it("keeps the open-network notice out of other sections", async () => {
    installServer({ auth: "network" });
    const user = await openSettings();
    expect(screen.queryByText(OPEN_MESSAGE)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Profile and security" }));
    expect(await screen.findByText(OPEN_MESSAGE)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Sign in with password" })).toBeTruthy();
  });

  it("asks for the PIN inside the hub and refuses to confirm before it", async () => {
    const server = installServer({ auth: "session" });
    server.live = true;
    const user = await openSettings();
    await user.click(screen.getByRole("button", { name: "Drafts" }));
    await user.click(await screen.findByRole("button", { name: "Review" }));
    await user.click(screen.getByRole("button", { name: "Confirm" }));

    const hub = screen.getByRole("dialog", { name: "Settings" });
    const pin = await within(hub).findByLabelText("PIN");
    expect(hub.querySelector(".fixed.inset-0")).toBeNull();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(server.confirms).toEqual([]);
    await user.type(pin, "123456");
    await user.click(within(hub).getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(server.confirms).toEqual(["d1"]));
  });

  it("shows a 403 session_required message inside the hub", async () => {
    installServer({ auth: "session", accountForbidden: true });
    const user = await openSettings();
    await user.click(screen.getByRole("button", { name: "Profile and security" }));
    const hub = screen.getByRole("dialog", { name: "Settings" });
    expect(await within(hub).findByText(OPEN_MESSAGE)).toBeTruthy();
    expect(within(hub).getByRole("button", { name: "Sign in with password" })).toBeTruthy();
  });
});

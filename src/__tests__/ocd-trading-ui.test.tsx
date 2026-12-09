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
    bodies: [] as string[],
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
      if (body.pin !== server.pin) return json({ error: { message: "wrong PIN" } }, 401);
      server.unlocked = true;
      return json({ ok: true, idleSecs: 900 });
    }
    if (url.endsWith("/api/trading/kill")) {
      server.killSwitch = true;
      server.unlocked = false;
      return json({ ok: true });
    }
    if (url.endsWith("/api/accounts") && method === "POST") {
      const account: FakeAccount = {
        id: `a${server.accounts.length + 1}`,
        label: String(body.label),
        platform: String(body.platform),
        mode: String(body.mode),
        hasSecret: Boolean(body.credential),
        tradingEnabled: false,
      };
      server.accounts.push(account);
      return json(account);
    }
    if (url.endsWith("/api/accounts")) return json(server.accounts);
    if (url.endsWith("/api/api-tokens")) return json([]);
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
    await user.click(screen.getByRole("button", { name: "Add account" }));
    await user.type(screen.getByLabelText("Label"), "FTMO 100k");
    await user.selectOptions(screen.getByLabelText("Platform"), "ctrader");
    await user.type(screen.getByLabelText("Password"), "hunter2-secret");
    await user.click(screen.getByRole("button", { name: "Save account" }));

    await screen.findByText("FTMO 100k");
    // The form is gone, so the password input is too, and the value is not
    // anywhere in the rendered output.
    expect(screen.queryByLabelText("Password")).toBeNull();
    expect(document.body.textContent).not.toContain("hunter2-secret");
    const [saved] = server.accounts;
    expect(saved?.hasSecret).toBe(true);
    expect(saved?.platform).toBe("ctrader");
    // The only body that ever carried the password is the create request.
    expect(server.bodies.filter((body) => body.includes("hunter2-secret"))).toHaveLength(1);
  });

  it("renders nothing outside an ocd build", () => {
    vi.stubEnv("VITE_OCD", "0");
    const { container } = render(<TradingGuard baseUrl="http://ocd.test" />);
    expect(container.firstChild).toBeNull();
  });
});

describe("the settings dialog stays reachable", () => {
  it("opens from the header and closes again", async () => {
    installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    expect(await screen.findByText("Trading settings")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

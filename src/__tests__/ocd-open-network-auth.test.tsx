import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { currentAuth, refreshAuth, setAuth } from "@/ocd/auth";
import { TradingGuard } from "@/ocd/TradingGuard";

const OPEN_MESSAGE = "You are on an open network, security settings need a password session";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer() {
  const server = {
    auth: "network" as "network" | "session",
    pinSet: false,
    pinCalls: 0,
    logins: [] as string[],
    logouts: 0,
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    const text = typeof init.body === "string" ? init.body : "";
    const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
    if (url.endsWith("/api/me")) {
      return json({ ok: true, auth: server.auth, user_id: 1 });
    }
    if (url.endsWith("/api/login")) {
      server.logins.push(String(body.password));
      if (body.password !== "secret") {
        return json({ error: { message: "wrong password" } }, 401);
      }
      server.auth = "session";
      return json({ ok: true, user_id: 1 });
    }
    if (url.endsWith("/api/logout") && method === "POST") {
      server.logouts += 1;
      server.auth = "network";
      return new Response(null, { status: 204 });
    }
    if (url.endsWith("/api/trading/state")) {
      return json({
        pinSet: server.pinSet,
        unlocked: false,
        killSwitch: false,
        idleSecs: 900,
      });
    }
    if (url.endsWith("/api/trading/pin") && method === "POST") {
      server.pinCalls += 1;
      if (server.auth !== "session") {
        return json(
          { error: { code: "session_required", message: "only a password session may set the PIN" } },
          403,
        );
      }
      server.pinSet = true;
      return json({ ok: true });
    }
    if (url.endsWith("/api/account") && method === "GET") {
      if (server.auth !== "session") {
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
    return json({ error: { message: "not found" } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  return server;
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
  setAuth(null);
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  setAuth(null);
});

describe("open network password session", () => {
  it("keeps auth in one place from /api/me", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json({ ok: true, auth: "network" })));
    expect(await refreshAuth("http://ocd.test")).toBe("network");
    expect(currentAuth()).toBe("network");
  });

  it("shows the open-network message and signs in from the PIN screen", async () => {
    const server = installServer();
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await user.click(await screen.findByRole("button", { name: "Trading locked" }));
    expect(await screen.findByText(OPEN_MESSAGE)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Sign in with password" }));

    await user.type(screen.getByLabelText("Password"), "secret");
    await user.click(screen.getByRole("button", { name: "Log in" }));
    await waitFor(() => expect(server.logins).toEqual(["secret"]));
    await waitFor(() => expect(screen.queryByText(OPEN_MESSAGE)).toBeNull());

    await user.type(await screen.findByLabelText("PIN"), "123456");
    await user.click(screen.getByRole("button", { name: "Set PIN" }));
    await waitFor(() => expect(server.pinCalls).toBe(1));
    expect(server.pinSet).toBe(true);
  });

  it("shows the same message with the button after a session_required refusal", async () => {
    const server = installServer();
    server.auth = "session";
    // The server disagrees with the stale client auth: the security route refuses.
    const original = fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        if (String(input).endsWith("/api/me")) {
          return json({ ok: true, auth: "session", user_id: 1 });
        }
        if (String(input).endsWith("/api/account")) {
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
        return original(input, init);
      }),
    );
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    await user.click(screen.getByRole("button", { name: "Account" }));
    expect(await screen.findByText(OPEN_MESSAGE)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with password" })).toBeInTheDocument();
  });

  it("returns to the open-network state after sign out", async () => {
    const server = installServer();
    server.auth = "session";
    const user = userEvent.setup();
    render(<TradingGuard baseUrl="http://ocd.test" />);

    await screen.findByRole("button", { name: "Trading locked" });
    await user.click(screen.getByRole("button", { name: "Trading settings" }));
    expect(screen.queryByText(OPEN_MESSAGE)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(server.logouts).toBe(1));
    expect(await screen.findByText(OPEN_MESSAGE)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign in with password" })).toBeInTheDocument();
  });
});

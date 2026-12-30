import { afterEach, describe, expect, it, vi } from "vitest";
import { guardUnauthorizedResponses, onSessionExpired } from "@/ocd/session";

function json(body: unknown, status: number): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("guardUnauthorizedResponses wrong-secret 401s (73.21b)", () => {
  it("does not treat a wrong PIN, PIN change or password as a session loss", async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/trading/unlock")) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 401);
      }
      if (url.endsWith("/api/trading/pin")) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 401);
      }
      if (url.endsWith("/api/account/password")) {
        return json({ error: { code: "wrong_password", message: "wrong current password" } }, 401);
      }
      if (url.endsWith("/api/accounts/a1")) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 401);
      }
      if (url.endsWith("/api/trading/agents/a1/ui-money")) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 401);
      }
      return json({ error: { code: "unauthorized", message: "login required" } }, 401);
    });
    vi.stubGlobal("fetch", fetchMock);
    const restore = guardUnauthorizedResponses();
    const expired = vi.fn();
    const off = onSessionExpired(expired);
    try {
      for (const [path, body] of [
        ["/api/trading/unlock", { pin: "000000" }],
        ["/api/trading/pin", { pin: "000000", currentPin: "000000" }],
        ["/api/account/password", { currentPassword: "wrong", newPassword: "newsecret" }],
        ["/api/accounts/a1", { pin: "000000" }],
        ["/api/trading/agents/a1/ui-money", { accountId: "a1", pin: "000000" }],
      ] as const) {
        await window.fetch(`http://ocd.test${path}`, {
          method: "POST",
          body: JSON.stringify(body),
        });
        expect(expired, path).not.toHaveBeenCalled();
      }
      // A normal call losing the session is still a session loss.
      await window.fetch("http://ocd.test/api/symbols");
      expect(expired).toHaveBeenCalledTimes(1);
    } finally {
      off();
      restore();
    }
  });

  it("ignores the login endpoint and expires on an ordinary 401 mutation", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.endsWith("/api/login")) {
          return json({ error: { message: "wrong password" } }, 401);
        }
        return json({ error: { code: "unauthorized", message: "login required" } }, 401);
      }),
    );
    const restore = guardUnauthorizedResponses();
    const expired = vi.fn();
    const off = onSessionExpired(expired);
    try {
      await window.fetch("http://ocd.test/api/login", { method: "POST" });
      expect(expired).not.toHaveBeenCalled();
      await window.fetch("http://ocd.test/api/accounts/a1", { method: "DELETE" });
      expect(expired).toHaveBeenCalledTimes(1);
    } finally {
      off();
      restore();
    }
  });
});

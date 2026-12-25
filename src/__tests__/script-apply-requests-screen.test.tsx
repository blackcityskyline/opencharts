import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TradingGuard } from "@/ocd/TradingGuard";

/**
 * 73.10: the owner's screen for agent script apply requests. It reads the
 * owner-session script routes, shows the diff and moves the pointer only via
 * Confirm.
 */

interface FakeRequest {
  id: string;
  scriptId: string;
  scriptName: string;
  version: number;
  origin: string;
  createdAt: number;
  fromVersion: number | null;
  diff: {
    lines: Array<{ op: "add" | "remove"; line: number; text: string }>;
    removed: number;
    added: number;
    unchanged: boolean;
  };
}

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function request(overrides: Partial<FakeRequest> = {}): FakeRequest {
  return {
    id: "req-1",
    scriptId: "script-1",
    scriptName: "Agent EMA",
    version: 2,
    origin: "agent:t1",
    createdAt: 1_766_000_000,
    fromVersion: 1,
    diff: {
      lines: [
        { op: "remove", line: 1, text: "old line" },
        { op: "add", line: 1, text: "new line" },
      ],
      removed: 1,
      added: 1,
      unchanged: false,
    },
    ...overrides,
  };
}

function installServer() {
  const server = {
    requests: [] as FakeRequest[],
    appliedVersion: 1 as number | null,
    confirms: [] as string[],
    rejects: [] as string[],
    conflict: false,
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    if (url.endsWith("/api/trading/state")) {
      return json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 });
    }
    if (url.endsWith("/api/scripts/apply-requests") && method === "GET") {
      return json({ requests: server.requests });
    }
    const action = url.match(/\/api\/scripts\/apply-requests\/([^/]+)\/(confirm|reject)$/);
    if (action && method === "POST") {
      const id = decodeURIComponent(action[1]!);
      const verb = action[2]!;
      const row = server.requests.find((item) => item.id === id);
      if (!row) {
        return json({ error: { code: "not_found", message: "no such apply request" } }, 404);
      }
      if (server.conflict) {
        return json(
          { error: { code: "not_pending", message: "the apply request is no longer pending" } },
          409,
        );
      }
      if (verb === "confirm") {
        server.confirms.push(id);
        server.appliedVersion = row.version;
      } else {
        server.rejects.push(id);
      }
      server.requests = server.requests.filter((item) => item.id !== id);
      return json(
        verb === "confirm"
          ? { id, scriptId: row.scriptId, version: row.version, appliedVersion: server.appliedVersion }
          : { id, state: "rejected" },
      );
    }
    return json({ error: { message: "not found" } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  return { server, fetchMock };
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

async function openScripts() {
  const user = userEvent.setup();
  render(<TradingGuard baseUrl="http://ocd.test" />);
  await user.click(await screen.findByRole("button", { name: "Trading settings" }));
  await user.click(screen.getByRole("button", { name: "Scripts" }));
  return user;
}

describe("owner screen for agent script requests", () => {
  it("lists a pending request with its diff and confirms it", async () => {
    const { server } = installServer();
    server.requests = [request()];
    const user = await openScripts();

    const row = await waitFor(() => {
      const found = document.querySelector("[data-script-request='req-1']");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(row.textContent).toContain("Agent EMA");
    expect(row.textContent).toContain("2");
    expect(row.textContent).toContain("agent:t1");
    expect(row.querySelector("[data-diff-removed]")?.textContent).toContain("old line");
    expect(row.querySelector("[data-diff-added]")?.textContent).toContain("new line");

    await user.click(screen.getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(server.confirms).toEqual(["req-1"]));
    expect(server.appliedVersion).toBe(2);
    await waitFor(() =>
      expect(document.querySelector("[data-script-request='req-1']")).toBeNull(),
    );
  });

  it("rejects a request without moving the applied pointer", async () => {
    const { server } = installServer();
    server.requests = [request()];
    const user = await openScripts();

    await user.click(await screen.findByRole("button", { name: "Reject" }));
    await waitFor(() => expect(server.rejects).toEqual(["req-1"]));
    expect(server.appliedVersion).toBe(1);
    expect(server.confirms).toEqual([]);
    await waitFor(() =>
      expect(document.querySelector("[data-script-request='req-1']")).toBeNull(),
    );
  });

  it("shows a resolved request's 409 and drops it from the list", async () => {
    const { server } = installServer();
    server.requests = [request()];
    server.conflict = true;
    const user = await openScripts();

    await user.click(await screen.findByRole("button", { name: "Confirm" }));
    await waitFor(() => {
      const error = document.querySelector("[data-script-requests-error]");
      expect(error?.textContent ?? "").toMatch(/no longer pending|resolved/i);
    });
    expect(document.querySelector("[data-script-request='req-1']")).toBeNull();
  });
});

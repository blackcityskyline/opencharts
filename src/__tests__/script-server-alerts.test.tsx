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

interface FakeArmRow {
  scriptId: string;
  name: string;
  symbol: string | null;
  interval: string | null;
  inputs: Record<string, unknown>;
  appliedVersion: number | null;
  lastBarTime: number | null;
  lastRunAt: number | null;
  lastDurationMs: number | null;
  lastError: string | null;
  limitFailures: number;
  armOnServer: boolean;
}

function installServer() {
  const server = {
    scripts: [
      {
        id: "script-1",
        name: "Alert script",
        kind: "indicator",
        appliedVersion: 1,
        createdAt: 1,
        latestVersion: 1,
        versionCount: 1,
      },
    ] as Array<{
      id: string;
      name: string;
      kind: string;
      appliedVersion: number | null;
      createdAt: number;
      latestVersion: number | null;
      versionCount: number;
      armOnServer?: boolean;
      armLastRunAt?: number | null;
      armLastDurationMs?: number | null;
      armLastError?: string | null;
      armLimitFailures?: number;
    }>,
    armed: [] as FakeArmRow[],
    armCalls: [] as Array<Record<string, unknown>>,
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    if (url.endsWith("/api/trading/state")) {
      return json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 });
    }
    if (url.endsWith("/api/scripts/apply-requests") && method === "GET") {
      return json({ requests: [] });
    }
    if (url.endsWith("/api/scripts") && method === "GET") {
      return json(server.scripts);
    }
    if (url.endsWith("/api/scripts/armed") && method === "GET") {
      return json({ armed: server.armed, limits: { perUser: 20, total: 100 } });
    }
    const arm = url.match(/\/api\/scripts\/([^/]+)\/arm$/);
    if (arm && method === "PATCH") {
      const id = decodeURIComponent(arm[1]!);
      const body = JSON.parse(String(init.body ?? "{}")) as Record<string, unknown>;
      server.armCalls.push(body);
      const row: FakeArmRow = {
        scriptId: id,
        name: "Alert script",
        symbol: (body.symbol as string | undefined) ?? null,
        interval: (body.interval as string | undefined) ?? null,
        inputs: (body.inputs as Record<string, unknown> | undefined) ?? {},
        appliedVersion: 1,
        lastBarTime: 1800000000,
        lastRunAt: 1766000000,
        lastDurationMs: 12,
        lastError: "boom",
        limitFailures: 0,
        armOnServer: Boolean(body.enabled),
      };
      server.armed = body.enabled ? [row] : [];
      return json(row);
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
  render(<TradingGuard baseUrl="http://ocd.test" selectedSymbol="EURUSD" timeframe="1m" />);
  await user.click(await screen.findByRole("button", { name: "Trading settings" }));
  await user.click(screen.getByRole("button", { name: "Scripts" }));
  return user;
}

describe("73.13 server script alert controls", () => {
  it("arms a script from the owner screen and lists its last run, duration and error", async () => {
    const { server } = installServer();
    const user = await openScripts();

    const toggle = await screen.findByLabelText("Arm Alert script on server");
    expect((toggle as HTMLInputElement).checked).toBe(false);
    await user.click(toggle);
    await waitFor(() =>
      expect(server.armCalls).toEqual([
        { enabled: true, symbol: "EURUSD", interval: "1m", inputs: {} },
      ]),
    );
    await waitFor(() => expect((toggle as HTMLInputElement).checked).toBe(true));
    const row = document.querySelector("[data-script-alert-row='script-1']")!;
    expect(row.querySelector("[data-script-alert-duration]")?.textContent).toContain("12 ms");
    expect(row.querySelector("[data-script-alert-error]")?.textContent).toContain("boom");

    await user.click(toggle);
    await waitFor(() =>
      expect(server.armCalls.at(-1)).toEqual({ enabled: false }),
    );
    await waitFor(() => expect((toggle as HTMLInputElement).checked).toBe(false));
  });

  it("keeps a disarmed script's last error and duration visible", async () => {
    const { server } = installServer();
    server.scripts = [
      {
        ...server.scripts[0]!,
        armOnServer: false,
        armLastRunAt: 1766000000,
        armLastDurationMs: 500,
        armLastError: "script exceeded its time budget",
        armLimitFailures: 3,
      },
    ];
    await openScripts();
    const row = await waitFor(() => {
      const found = document.querySelector("[data-script-alert-row='script-1']");
      expect(found).not.toBeNull();
      return found!;
    });
    expect((screen.getByLabelText("Arm Alert script on server") as HTMLInputElement).checked).toBe(false);
    expect(row.querySelector("[data-script-alert-duration]")?.textContent).toContain("500 ms");
    expect(row.querySelector("[data-script-alert-error]")?.textContent).toContain("time budget");
  });

  it("shows armed scripts from the server list with their last error", async () => {
    const { server } = installServer();
    server.armed = [
      {
        scriptId: "script-1",
        name: "Alert script",
        symbol: "EURUSD",
        interval: "1m",
        inputs: {},
        appliedVersion: 1,
        lastBarTime: 1800000000,
        lastRunAt: 1766000000,
        lastDurationMs: 12,
        lastError: "time budget",
        limitFailures: 1,
        armOnServer: true,
      },
    ];
    await openScripts();
    const row = await waitFor(() => {
      const found = document.querySelector("[data-script-alert-row='script-1']");
      expect(found).not.toBeNull();
      return found!;
    });
    expect((screen.getByLabelText("Arm Alert script on server") as HTMLInputElement).checked).toBe(true);
    expect(row.querySelector("[data-script-alert-duration]")?.textContent).toContain("12 ms");
    expect(row.querySelector("[data-script-alert-error]")?.textContent).toContain("time budget");
  });
});

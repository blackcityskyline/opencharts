import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { TradingGuard } from "@/ocd/TradingGuard";
import { toast, type ToastPayload } from "@/services/toast";

/**
 * 51.7 against a fake ocd: the Drafts list and the confirmation sheet, with the
 * server's own rules (expiry, the live PIN) answered as ocd answers them.
 */

interface FakeDraft {
  id: string;
  accountId: string;
  accountLabel: string;
  origin: string;
  symbol: string;
  side: string;
  kind: string;
  lots: number;
  price: number | null;
  stop: number | null;
  take: number | null;
  note: string;
  riskMoney: number | null;
  riskPercent: number | null;
  createdAt: number;
  expiresAt: number;
}

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function draft(overrides: Partial<FakeDraft> = {}): FakeDraft {
  return {
    id: "d1",
    accountId: "paper-1",
    accountLabel: "Paper",
    origin: "agent:t1",
    symbol: "EURUSD",
    side: "Buy",
    kind: "Market",
    lots: 0.1,
    price: null,
    stop: 1.09,
    take: 1.12,
    note: "break of the box",
    riskMoney: 12.5,
    riskPercent: 1.25,
    createdAt: 1_766_000_000,
    expiresAt: 1_766_000_900,
    ...overrides,
  };
}

function installServer() {
  const server = {
    pinSet: true,
    pin: "123456",
    unlocked: false,
    live: false,
    expired: false,
    drafts: [] as FakeDraft[],
    confirms: [] as string[],
    rejects: [] as string[],
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    const text = typeof init.body === "string" ? init.body : "";
    const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
    const headers = (init.headers ?? {}) as Record<string, string>;

    if (url.endsWith("/api/trading/state")) {
      return json({
        pinSet: server.pinSet,
        unlocked: server.unlocked,
        killSwitch: false,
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
    if (url.endsWith("/api/trading/pin")) {
      if (server.pinSet && body.currentPin !== server.pin) {
        return json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 403);
      }
      server.pin = String(body.pin);
      server.pinSet = true;
      return json({ ok: true });
    }
    if (url.endsWith("/api/trading/drafts") && method === "GET") {
      return json({ drafts: server.drafts });
    }
    const action = url.match(/\/api\/trading\/drafts\/([^/]+)\/(confirm|reject)$/);
    const id = action?.[1];
    const verb = action?.[2];
    if (id && verb && method === "POST") {
      const row = server.drafts.find((item) => item.id === id);
      if (!row) return json({ error: { code: "not_found", message: "no such draft" } }, 404);
      if (headers["x-ocd-account"] !== row.accountId) {
        return json({ error: { message: "wrong account" } }, 400);
      }
      if (verb === "confirm") {
        if (server.live && !server.unlocked) {
          return json({ error: { code: "locked", message: "trading is locked" } }, 403);
        }
        if (server.expired) {
          return json(
            { error: { code: "draft_expired", message: "the draft expired unconfirmed" } },
            403,
          );
        }
        server.confirms.push(id);
        server.drafts = server.drafts.filter((item) => item.id !== id);
        return json({ executed: true, accountId: row.accountId, order: {} });
      }
      server.rejects.push(id);
      server.drafts = server.drafts.filter((item) => item.id !== id);
      return json({ id, state: "rejected" });
    }
    return json({ error: { message: "not found" } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  return server;
}

function captureToasts() {
  const list: ToastPayload[] = [];
  const stop = toast.subscribe((entry) => list.push(entry));
  return { list, stop };
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

async function openDrafts() {
  const user = userEvent.setup();
  render(<TradingGuard baseUrl="http://ocd.test" />);
  await user.click(await screen.findByRole("button", { name: "Trading settings" }));
  await user.click(screen.getByRole("button", { name: "Drafts" }));
  return user;
}

describe("agent drafts", () => {
  it("shows the draft, its risk, and places it on confirm", async () => {
    const server = installServer();
    server.drafts = [draft()];
    const toasts = captureToasts();
    const user = await openDrafts();

    expect(await screen.findByText(/EURUSD · Buy 0.1/)).toBeTruthy();
    expect(screen.getByText(/Risk 12.50 \(1.25%\)/)).toBeTruthy();
    expect(screen.getByText("break of the box")).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Review" }));
    const sheet = screen.getByRole("region", { name: /EURUSD · Buy 0.1/ });
    expect(sheet.textContent).toContain("1.09000");
    expect(sheet.textContent).toContain("1.12000");
    await user.click(screen.getByRole("button", { name: "Confirm" }));

    await waitFor(() => expect(server.confirms).toEqual(["d1"]));
    await waitFor(() => expect(screen.getByText(/No drafts waiting/)).toBeTruthy());
    expect(toasts.list.some((entry) => entry.title === "Draft placed")).toBe(true);
    toasts.stop();
  });

  it("rejects a draft without placing it", async () => {
    const server = installServer();
    server.drafts = [draft()];
    const toasts = captureToasts();
    const user = await openDrafts();

    await user.click(await screen.findByRole("button", { name: "Reject" }));

    await waitFor(() => expect(server.rejects).toEqual(["d1"]));
    expect(server.confirms).toEqual([]);
    await waitFor(() => expect(screen.getByText(/No drafts waiting/)).toBeTruthy());
    expect(toasts.list.some((entry) => entry.title === "Draft rejected")).toBe(true);
    toasts.stop();
  });

  it("says why an expired draft cannot be placed", async () => {
    const server = installServer();
    server.drafts = [draft()];
    server.expired = true;
    const toasts = captureToasts();
    const user = await openDrafts();

    await user.click(await screen.findByRole("button", { name: "Review" }));
    await user.click(screen.getByRole("button", { name: "Confirm" }));

    await waitFor(() =>
      expect(
        toasts.list.some(
          (entry) => entry.title === "Confirm failed" && /expired/i.test(entry.message),
        ),
      ).toBe(true),
    );
    expect(server.confirms).toEqual([]);
    toasts.stop();
  });

  it("asks to unlock with the PIN after setting the first one", async () => {
    const server = installServer();
    server.pinSet = false;
    server.live = true;
    server.drafts = [draft({ accountId: "live-1", accountLabel: "Live" })];
    const user = await openDrafts();

    await user.click(await screen.findByRole("button", { name: "Review" }));
    await user.click(screen.getByRole("button", { name: "Confirm" }));

    await user.type(await screen.findByLabelText("PIN"), "654321");
    await user.type(screen.getByLabelText("Repeat PIN"), "654321");
    await user.click(screen.getByRole("button", { name: "Set PIN" }));

    // The guard now knows a PIN exists: ask to unlock instead of setting it again.
    await user.type(await screen.findByLabelText("PIN"), "654321");
    await user.click(await screen.findByRole("button", { name: "Unlock" }));

    await waitFor(() => expect(server.confirms).toEqual(["d1"]));
  });

  it("asks for the PIN before confirming on a live account", async () => {
    const server = installServer();
    server.live = true;
    server.drafts = [
      draft({ accountId: "live-1", accountLabel: "Live", price: 1.1, stop: 1.09, take: 1.12 }),
    ];
    const user = await openDrafts();

    await user.click(await screen.findByRole("button", { name: "Review" }));
    await user.click(screen.getByRole("button", { name: "Confirm" }));

    // Refused with `locked`: the PIN dialog opens instead of placing.
    const pin = await screen.findByLabelText("PIN");
    expect(server.confirms).toEqual([]);
    await user.type(pin, "123456");
    await user.click(screen.getByRole("button", { name: "Unlock" }));

    await waitFor(() => expect(server.confirms).toEqual(["d1"]));
    await waitFor(() => expect(screen.getByText(/No drafts waiting/)).toBeTruthy());
  });
});

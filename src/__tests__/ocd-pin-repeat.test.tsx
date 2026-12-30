import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TradingGuard } from "@/ocd/TradingGuard";
import { setAuth } from "@/ocd/auth";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer() {
  const server = { pinSet: false, pinCalls: [] as string[] };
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
          pinSet: server.pinSet,
          unlocked: false,
          killSwitch: false,
          idleSecs: 900,
        });
      }
      if (url.endsWith("/api/trading/pin") && method === "POST") {
        server.pinCalls.push(String(body.pin ?? ""));
        server.pinSet = true;
        return json({ ok: true });
      }
      return json({ error: { message: "not found" } }, 404);
    }),
  );
  return server;
}

async function openCreatePin() {
  const user = userEvent.setup();
  render(<TradingGuard baseUrl="http://ocd.test" />);
  await user.click(await screen.findByRole("button", { name: "Trading locked" }));
  const dialog = screen.getByRole("dialog");
  return { user, dialog };
}

beforeEach(() => {
  vi.stubEnv("VITE_OCD", "1");
  localStorage.clear();
  setAuth(null);
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  localStorage.clear();
  setAuth(null);
});

describe("PIN creation confirmation (74.7)", () => {
  it("blocks submitting a new PIN when the two fields differ", async () => {
    const server = installServer();
    const { user, dialog } = await openCreatePin();
    const pin = within(dialog).getByLabelText("PIN");
    const repeat = within(dialog).getByLabelText("Repeat PIN");
    await user.type(pin, "123456");
    await user.type(repeat, "654321");

    expect(within(dialog).getByText("PINs do not match")).toBeTruthy();
    const button = within(dialog).getByRole("button", { name: "Set PIN" });
    expect(button).toBeDisabled();
    fireEvent.submit(pin.closest("form")!);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(server.pinCalls).toEqual([]);
  });

  it("sends exactly one matching PIN", async () => {
    const server = installServer();
    const { user, dialog } = await openCreatePin();
    await user.type(within(dialog).getByLabelText("PIN"), "123456");
    await user.type(within(dialog).getByLabelText("Repeat PIN"), "123456");

    expect(within(dialog).queryByText("PINs do not match")).toBeNull();
    const button = within(dialog).getByRole("button", { name: "Set PIN" });
    expect(button).toBeEnabled();
    await user.click(button);
    await waitFor(() => expect(server.pinCalls).toEqual(["123456"]));
  });

  it("treats autofill and manual typing the same", async () => {
    const manual = installServer();
    const first = await openCreatePin();
    await first.user.type(within(first.dialog).getByLabelText("PIN"), "123456");
    await first.user.type(within(first.dialog).getByLabelText("Repeat PIN"), "123456");
    await first.user.click(within(first.dialog).getByRole("button", { name: "Set PIN" }));
    await waitFor(() => expect(manual.pinCalls).toEqual(["123456"]));
    cleanup();

    const autofilled = installServer();
    const second = await openCreatePin();
    const pin = within(second.dialog).getByLabelText("PIN") as HTMLInputElement;
    const repeat = within(second.dialog).getByLabelText("Repeat PIN") as HTMLInputElement;
    pin.value = "123456";
    repeat.value = "123456";
    await second.user.click(within(second.dialog).getByRole("button", { name: "Set PIN" }));
    await waitFor(() => expect(autofilled.pinCalls).toEqual(["123456"]));
    expect(autofilled.pinCalls).toEqual(manual.pinCalls);
  });
});


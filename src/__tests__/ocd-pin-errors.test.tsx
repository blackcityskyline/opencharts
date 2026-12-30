import { useEffect, useState } from "react";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TradingGuard } from "@/ocd/TradingGuard";
import { guardUnauthorizedResponses, onSessionExpired } from "@/ocd/session";
import { setAuth } from "@/ocd/auth";

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function ChartShell() {
  const [expired, setExpired] = useState(false);
  useEffect(() => onSessionExpired(() => setExpired(true)), []);
  if (expired) return <div>Password form</div>;
  return (
    <>
      <TradingGuard baseUrl="http://ocd.test" />
      <div>chart</div>
    </>
  );
}

function installServer(unlockResponse: () => Response) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/me")) return json({ ok: true, auth: "session", user_id: 1 });
      if (url.endsWith("/api/trading/state")) {
        return json({ pinSet: true, unlocked: false, killSwitch: false, idleSecs: 900 });
      }
      if (url.endsWith("/api/trading/unlock")) return unlockResponse();
      return json({ error: { message: "not found" } }, 404);
    }),
  );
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

async function openUnlock() {
  const user = userEvent.setup();
  render(<ChartShell />);
  let restore = () => {};
  act(() => {
    restore = guardUnauthorizedResponses();
  });
  await user.click(await screen.findByRole("button", { name: "Trading locked" }));
  return { user, restore };
}

async function submitPin(user: ReturnType<typeof userEvent.setup>, pin: string) {
  const dialog = screen.getByRole("dialog");
  await user.type(within(dialog).getByLabelText("PIN"), pin);
  await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
  return dialog;
}

describe("PIN errors stay in the unlock dialog (73.21b)", () => {
  it("a wrong PIN shows wrong PIN and never expires the session", async () => {
    installServer(() => json({ error: { code: "unauthorized", message: "wrong PIN" } }, 401));
    const { user, restore } = await openUnlock();
    try {
      const dialog = await submitPin(user, "000000");
      expect(await within(dialog).findByText("wrong PIN")).toBeTruthy();
      expect(screen.getByText("chart")).toBeTruthy();
      expect(screen.queryByText("Password form")).toBeNull();
      expect(screen.getByRole("dialog")).toBeTruthy();
    } finally {
      restore();
    }
  });

  it("a 403 wrong_pin shows wrong PIN inline", async () => {
    installServer(() => json({ error: { code: "wrong_pin", message: "wrong PIN" } }, 403));
    const { user, restore } = await openUnlock();
    try {
      const dialog = await submitPin(user, "000000");
      expect(await within(dialog).findByText("wrong PIN")).toBeTruthy();
      expect(within(dialog).queryByText(/attempts left/)).toBeNull();
      expect(screen.getByText("chart")).toBeTruthy();
    } finally {
      restore();
    }
  });

  it("shows the attempts left only when the server sends it", async () => {
    installServer(() =>
      json(
        { error: { code: "wrong_pin", message: "wrong PIN", attemptsLeft: 2 } },
        403,
      ),
    );
    const { user, restore } = await openUnlock();
    try {
      const dialog = await submitPin(user, "000000");
      expect(await within(dialog).findByText("wrong PIN, 2 attempts left")).toBeTruthy();
    } finally {
      restore();
    }
  });

  it("shows the lockout message on 429", async () => {
    installServer(() =>
      json(
        { error: { code: "too_many_attempts", message: "too many wrong PINs, retry in ten minutes" } },
        429,
      ),
    );
    const { user, restore } = await openUnlock();
    try {
      const dialog = await submitPin(user, "000000");
      expect(
        await within(dialog).findByText("too many attempts, retry in ten minutes"),
      ).toBeTruthy();
      expect(screen.getByText("chart")).toBeTruthy();
    } finally {
      restore();
    }
  });
});

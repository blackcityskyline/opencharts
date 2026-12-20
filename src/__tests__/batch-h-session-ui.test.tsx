import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

const syncControl = vi.hoisted(() => ({
  ready: Promise.resolve() as Promise<void>,
  stop: vi.fn(),
}));

vi.mock("@/ocd/sync", () => ({
  startOcdSync: () => ({ ready: syncControl.ready, stop: syncControl.stop }),
}));

import { OcdLoginGate } from "@/ocd/LoginGate";
import { sessionExpired } from "@/ocd/session";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("ocd login gate session races", () => {
  it("does not mount the terminal when the session expires while sync is still running", async () => {
    let resolveSync!: () => void;
    syncControl.ready = new Promise<void>((resolve) => {
      resolveSync = resolve;
    });
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal(
      "fetch",
      vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(401, { error: { code: "unauthorized" } }))
        .mockResolvedValueOnce(jsonResponse(200, { ok: true, user_id: 1 })),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    fireEvent.change(await screen.findByLabelText("Password"), {
      target: { value: "secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Log in" }));
    expect(await screen.findByText("Syncing…")).toBeInTheDocument();

    act(() => {
      sessionExpired();
    });
    expect(await screen.findByLabelText("Password")).toBeInTheDocument();

    await act(async () => {
      resolveSync();
      await Promise.resolve();
    });
    expect(screen.queryByText("terminal")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toBeInTheDocument();
  });
});

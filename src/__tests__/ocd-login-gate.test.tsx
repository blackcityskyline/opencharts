import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OcdLoginGate } from "@/ocd/LoginGate";
import { settingsSync } from "@/lib/settings-sync";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.resetModules();
});

describe("ocd login gate", () => {
  it("renders the terminal when the session is valid", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => jsonResponse(200, { ok: true })));
    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByText("terminal")).toBeInTheDocument();
  });

  it("asks for the password on 401 and unlocks after login", async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(jsonResponse(401, { error: { code: "unauthorized" } }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    vi.stubGlobal("fetch", fetchMock);

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByLabelText("Password")).toBeInTheDocument();
    expect(screen.queryByText("terminal")).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Password"), { target: { value: "secret" } });
    fireEvent.click(screen.getByRole("button", { name: "Log in" }));

    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(fetchMock).toHaveBeenLastCalledWith(
      "http://ocd.test/api/login",
      expect.objectContaining({ method: "POST" }),
    );
  });

  it("shows the password form before the provider boots", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubEnv("VITE_ADAPTER", "oanda");
    vi.resetModules();
    const { Root } = await import("@/Root");

    const fetchMock = vi.fn(async () =>
      jsonResponse(401, { error: { code: "unauthorized" } }),
    );
    vi.stubGlobal("fetch", fetchMock);

    render(<Root />);

    expect(await screen.findByLabelText("Password")).toBeInTheDocument();
    expect(screen.queryByText("The market data adapter failed to load")).not.toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url] = fetchMock.mock.calls[0] as unknown as [string];
    expect(url).toBe("/api/me");
  });

  it("retries the session check when the server comes back", async () => {
    const fetchMock = vi
      .fn<typeof fetch>()
      .mockRejectedValueOnce(new TypeError("network down"))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    vi.stubGlobal("fetch", fetchMock);

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByText("Server unreachable.")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Retry" }));

    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("shows the form again when the session expires mid-use", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) =>
        String(input).endsWith("/api/me")
          ? jsonResponse(200, { ok: true })
          : jsonResponse(401, { error: { code: "unauthorized" } }),
      ),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByText("terminal")).toBeInTheDocument();

    // The gate wrapped window.fetch, so any later /api 401 is caught.
    await act(async () => {
      await window.fetch("http://ocd.test/api/kv/oc_indicators");
    });

    expect(await screen.findByLabelText("Password")).toBeInTheDocument();
  });

  it("keys the settings cache by the session user and clears it on sign-out", async () => {
    localStorage.setItem(
      "oc_settings_cache_v1:1",
      JSON.stringify({ layouts: { rev: 1, doc: { active: "user-one" } } }),
    );
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) =>
        String(input).endsWith("/api/me")
          ? jsonResponse(200, { ok: true, user_id: 1 })
          : jsonResponse(401, { error: { code: "unauthorized" } }),
      ),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(settingsSync.cached("layouts")?.doc).toEqual({ active: "user-one" });

    await act(async () => {
      await window.fetch("http://ocd.test/api/kv/oc_indicators");
    });

    expect(await screen.findByLabelText("Password")).toBeInTheDocument();
    expect(settingsSync.cached("layouts")).toBeUndefined();
    expect(localStorage.getItem("oc_settings_cache_v1:1")).toBeNull();
    settingsSync.clear();
    localStorage.clear();
  });

  it("reads the signed-in user's settings cache after login", async () => {
    localStorage.setItem(
      "oc_settings_cache_v1:2",
      JSON.stringify({ layouts: { rev: 1, doc: { active: "user-two" } } }),
    );
    vi.stubGlobal(
      "fetch",
      vi
        .fn<typeof fetch>()
        .mockResolvedValueOnce(jsonResponse(401, { error: { code: "unauthorized" } }))
        .mockResolvedValueOnce(jsonResponse(200, { ok: true, user_id: 2 })),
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

    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(settingsSync.cached("layouts")?.doc).toEqual({ active: "user-two" });
    settingsSync.clear();
    localStorage.clear();
  });

  it("says when the server cannot be reached", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("network down");
      }),
    );
    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByText("Server unreachable.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });
});

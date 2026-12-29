import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
  syncControl.ready = Promise.resolve();
});

describe("ocd login gate races", () => {
  it("enters the terminal when another /api 401 lands between the click and the login answer", async () => {
    vi.stubEnv("VITE_OCD", "1");
    let resolveLogin!: (response: Response) => void;
    const loginPromise = new Promise<Response>((resolve) => {
      resolveLogin = resolve;
    });
    const fetchMock = vi.fn<typeof fetch>(async (input) => {
      const url = String(input);
      if (url.endsWith("/api/login")) return loginPromise;
      return jsonResponse(401, { error: { code: "unauthorized" } });
    });
    vi.stubGlobal("fetch", fetchMock);

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    fireEvent.change(await screen.findByLabelText("Password"), {
      target: { value: "secret" },
    });
    const button = screen.getByRole("button", { name: "Log in" });
    fireEvent.click(button);
    await waitFor(() =>
      expect(fetchMock).toHaveBeenCalledWith(
        "http://ocd.test/api/login",
        expect.objectContaining({ method: "POST" }),
      ),
    );
    expect(button).toBeDisabled();

    await act(async () => {
      const other = await window.fetch("http://ocd.test/api/kv/oc_indicators");
      expect(other.status).toBe(401);
    });
    await act(async () => {
      resolveLogin(jsonResponse(200, { ok: true, user_id: 1 }));
      await Promise.resolve();
    });

    expect(await screen.findByText("terminal")).toBeInTheDocument();
  });

  it("ignores a 401 before the click and still logs in", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/login")) return jsonResponse(200, { ok: true, user_id: 1 });
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    expect(await screen.findByLabelText("Password")).toBeInTheDocument();
    await act(async () => {
      await window.fetch("http://ocd.test/api/kv/oc_indicators");
    });
    expect(screen.getByLabelText("Password")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Password"), { target: { value: "secret" } });
    fireEvent.click(screen.getByRole("button", { name: "Log in" }));
    expect(await screen.findByText("terminal")).toBeInTheDocument();
  });

  it("recovers a stale successful login by checking /api/me", async () => {
    let resolveLogin!: (response: Response) => void;
    const loginPromise = new Promise<Response>((resolve) => {
      resolveLogin = resolve;
    });
    let meCalls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/login")) return loginPromise;
        if (url.endsWith("/api/me")) {
          meCalls += 1;
          return meCalls === 1
            ? jsonResponse(401, { error: { code: "unauthorized" } })
            : jsonResponse(200, { ok: true, user_id: 1 });
        }
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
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
    await waitFor(() => expect(meCalls).toBe(1));

    act(() => {
      sessionExpired();
    });
    await act(async () => {
      resolveLogin(jsonResponse(200, { ok: true, user_id: 1 }));
      await Promise.resolve();
    });

    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(meCalls).toBe(2);
  });

  it("shows the login form with the reason when sync fails after login", async () => {
    vi.stubEnv("VITE_OCD", "1");
    let rejectSync!: (error: Error) => void;
    syncControl.ready = new Promise<void>((_, reject) => {
      rejectSync = reject;
    });
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/login")) return jsonResponse(200, { ok: true, user_id: 1 });
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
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

    await act(async () => {
      rejectSync(new Error("sync broken"));
      await Promise.resolve();
    });
    expect(await screen.findByText(/sync broken/i)).toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toBeInTheDocument();
    expect(screen.queryByText("terminal")).not.toBeInTheDocument();
  });

  it("submits when Enter is pressed in the password field", async () => {
    const fetchMock = vi.fn<typeof fetch>(async (input) => {
      const url = String(input);
      if (url.endsWith("/api/login")) return jsonResponse(200, { ok: true, user_id: 1 });
      return jsonResponse(401, { error: { code: "unauthorized" } });
    });
    vi.stubGlobal("fetch", fetchMock);

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    const input = await screen.findByLabelText("Password");
    fireEvent.change(input, { target: { value: "secret" } });
    fireEvent.keyDown(input, { key: "Enter", code: "Enter" });
    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledWith(
      "http://ocd.test/api/login",
      expect.objectContaining({ method: "POST" }),
    );
  });

  it("sends the visible password when browser autofill skipped the change event", async () => {
    const sent: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input, init) => {
        const url = String(input);
        if (url.endsWith("/api/login")) {
          const body = JSON.parse(String(init?.body ?? "{}")) as { password?: string };
          sent.push(String(body.password ?? ""));
          if (body.password === "secret") return jsonResponse(200, { ok: true, user_id: 1 });
          return jsonResponse(401, { error: { message: "wrong name or password" } });
        }
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    const input = (await screen.findByLabelText("Password")) as HTMLInputElement;
    // Password managers can fill the DOM without firing React's onChange.
    input.value = "secret";
    fireEvent.keyDown(input, { key: "Enter", code: "Enter" });
    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(sent).toEqual(["secret"]);
  });

  it("submits the visible autofilled password when Log in is clicked", async () => {
    const sent: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input, init) => {
        const url = String(input);
        if (url.endsWith("/api/login")) {
          const body = JSON.parse(String(init?.body ?? "{}")) as { password?: string };
          sent.push(String(body.password ?? ""));
          if (body.password === "secret") return jsonResponse(200, { ok: true, user_id: 1 });
          return jsonResponse(401, { error: { message: "wrong name or password" } });
        }
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    const input = (await screen.findByLabelText("Password")) as HTMLInputElement;
    input.value = "secret";
    fireEvent.click(screen.getByRole("button", { name: "Log in" }));
    expect(await screen.findByText("terminal")).toBeInTheDocument();
    expect(sent).toEqual(["secret"]);
  });

  it("shows the server's message for a wrong password and keeps the form", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn<typeof fetch>(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/login")) {
          return jsonResponse(401, { error: { message: "wrong password" } });
        }
        return jsonResponse(401, { error: { code: "unauthorized" } });
      }),
    );

    render(
      <OcdLoginGate baseUrl="http://ocd.test">
        <div>terminal</div>
      </OcdLoginGate>,
    );
    fireEvent.change(await screen.findByLabelText("Password"), {
      target: { value: "nope" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Log in" }));
    expect(await screen.findByText("wrong password")).toBeInTheDocument();
    expect(screen.getByLabelText("Password")).toBeInTheDocument();
    expect(screen.queryByText("terminal")).not.toBeInTheDocument();
  });
});

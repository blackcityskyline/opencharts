// 66.1 — Settings → Sources → Proxies. The panel is a list plus one form; the
// claims pinned here are that a password is sent once and never prefilled, and
// that a test answer carries its error class and time.
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ProxiesPanel } from "@/pages/trading/ProxiesPanel";

interface FakeProfile {
  id: string;
  name: string;
  kind: string;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  createdAt: number;
}

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function installServer(rows: FakeProfile[] = []) {
  const server = {
    rows,
    bodies: [] as Array<Record<string, unknown>>,
    report: { ok: true, ms: 37, detail: "tunnel to example.com:443 is up" } as {
      ok: boolean;
      ms: number;
      detail?: string;
      error?: string;
      errorClass?: string;
    },
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
      const url = String(input);
      const method = init.method ?? "GET";
      const text = typeof init.body === "string" ? init.body : "";
      const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
      if (text) server.bodies.push(body);
      const test = url.match(/\/api\/proxies\/([^/]+)\/test$/);
      if (test && method === "POST") return json(server.report);
      if (url.endsWith("/api/proxies") && method === "GET") return json(server.rows);
      if (url.endsWith("/api/proxies") && method === "POST") {
        const created: FakeProfile = {
          id: `p${server.rows.length + 1}`,
          name: String(body.name),
          kind: String(body.kind),
          host: String(body.host),
          port: Number(body.port),
          username: String(body.username ?? ""),
          hasPassword: Boolean(body.password),
          createdAt: 1,
        };
        server.rows.push(created);
        return json(created);
      }
      const one = url.match(/\/api\/proxies\/([^/]+)$/);
      if (one && method === "PATCH") {
        const row = server.rows.find((candidate) => candidate.id === one[1]);
        if (!row) return json({ error: { message: "no such proxy" } }, 404);
        Object.assign(row, body);
        return json(row);
      }
      if (one && method === "DELETE") {
        server.rows = server.rows.filter((candidate) => candidate.id !== one[1]);
        return json({ ok: true });
      }
      return json({ error: { message: "not found" } }, 404);
    }),
  );
  return server;
}

const EXISTING: FakeProfile = {
  id: "p1",
  name: "office",
  kind: "socks5h",
  host: "198.51.100.2",
  port: 1080,
  username: "proxy-user",
  hasPassword: true,
  createdAt: 1,
};

describe("Settings → Proxies", () => {
  beforeEach(() => vi.unstubAllGlobals());
  afterEach(() => vi.unstubAllGlobals());

  it("lists a profile and saves a new one with its password", async () => {
    const server = installServer([{ ...EXISTING }]);
    render(<ProxiesPanel />);

    await screen.findByText("office");
    expect(screen.getByText(/198\.51\.100\.2:1080/)).toBeTruthy();
    expect(screen.getByText(/password stored/)).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: /Add proxy/ }));
    await userEvent.type(screen.getByLabelText("Proxy name"), "laptop");
    await userEvent.type(screen.getByLabelText("Proxy host"), "127.0.0.1");
    await userEvent.clear(screen.getByLabelText("Proxy port"));
    await userEvent.type(screen.getByLabelText("Proxy port"), "7890");
    await userEvent.type(screen.getByLabelText("Proxy password"), "s3cret");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(server.rows).toHaveLength(2));
    const sent = server.bodies.find((body) => body.name === "laptop");
    expect(sent).toMatchObject({ name: "laptop", host: "127.0.0.1", port: 7890, password: "s3cret" });
    // The form closes and the password is gone from the screen.
    await screen.findByText("laptop");
    expect(screen.queryByLabelText("Proxy password")).toBeNull();
  });

  it("keeps an unchanged password and asks for a test target", async () => {
    const server = installServer([{ ...EXISTING }]);
    render(<ProxiesPanel />);
    await screen.findByText("office");

    await userEvent.click(screen.getByRole("button", { name: "Edit office" }));
    // The stored password is never sent back, so the box starts empty.
    const password = screen.getByLabelText("Proxy password") as HTMLInputElement;
    expect(password.value).toBe("");
    expect(password.type).toBe("password");
    await userEvent.type(screen.getByLabelText("Proxy host"), "!");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(server.bodies.some((body) => body.name === "office")).toBe(true));
    const sent = server.bodies.find((body) => body.name === "office");
    // An empty password box must not delete or replace the stored secret.
    expect(sent?.password).toBeUndefined();

    await userEvent.click(screen.getByRole("button", { name: "Test office" }));
    await screen.findByText(/type the host/);
  });

  it("rejects a port above 65535 before calling the server", async () => {
    const server = installServer();
    render(<ProxiesPanel />);
    await screen.findByText("No proxy yet.");
    await userEvent.click(screen.getByRole("button", { name: /Add proxy/ }));
    await userEvent.type(screen.getByLabelText("Proxy name"), "bad");
    await userEvent.type(screen.getByLabelText("Proxy host"), "127.0.0.1");
    await userEvent.clear(screen.getByLabelText("Proxy port"));
    await userEvent.type(screen.getByLabelText("Proxy port"), "70000");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await screen.findByText(/between 1 and 65535/);
    expect(server.bodies).toHaveLength(0);
  });

  it("shows the class and time of a failed test", async () => {
    const server = installServer([{ ...EXISTING }]);
    server.report = {
      ok: false,
      ms: 12,
      error: "the proxy rejected the username or password (407)",
      errorClass: "auth",
    };
    render(<ProxiesPanel />);
    await screen.findByText("office");

    await userEvent.type(screen.getByLabelText("Test target host"), "api-fxtrade.oanda.com");
    await userEvent.click(screen.getByRole("button", { name: "Test office" }));

    const line = await screen.findByText(/auth/);
    expect(line.textContent).toContain("12 ms");
    expect(line.textContent).toContain("username or password");
  });
});

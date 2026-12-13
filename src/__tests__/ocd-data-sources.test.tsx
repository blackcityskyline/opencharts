import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { DataSourcesTab } from "@/pages/trading/DataSourcesPanel";

/**
 * Settings → Sources against a fake server (docs/ROADMAP.md → 50.6).
 *
 * Three claims: a kind exists on the screen because the server declared it, a
 * secret is typed once and is neither kept in the form nor echoed back by the
 * server's own failure text, and a public venue is one click.
 */

interface FakeKind {
  id: string;
  label: string;
  help: string;
  environments: string[];
  fields: Array<{
    key: string;
    label: string;
    secret: boolean;
    required: boolean;
    help: string;
    link: string;
  }>;
}

interface FakeSource {
  id: string;
  kind: string;
  label: string;
  environment: string;
  enabled: boolean;
  status: string;
  hasSecret: boolean;
  updatedAt: number;
  symbols: string[];
  statusDetail?: string;
  fallbackDirect?: boolean;
  proxyName?: string;
  proxyUsed?: string | null;
}

interface FakeProxy {
  id: string;
  name: string;
  kind: string;
  host: string;
  port: number;
  username: string;
  hasPassword: boolean;
  createdAt: number;
  lastTestAt: number;
  lastTestError: string;
}

interface FakeServer {
  kinds: FakeKind[];
  sources: FakeSource[];
  proxies: FakeProxy[];
  bodies: Array<Record<string, unknown>>;
  calls: string[];
  testResult: { ok: boolean; detail?: string; error?: string };
}

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

const KINDS: FakeKind[] = [
  {
    id: "oanda",
    label: "OANDA v20",
    help: "Practice account",
    environments: ["practice"],
    fields: [
      { key: "token", label: "API token", secret: true, required: true, help: "", link: "" },
      { key: "account", label: "Account id", secret: false, required: true, help: "", link: "" },
    ],
  },
  {
    id: "binance",
    label: "Binance",
    help: "Public market data",
    environments: [],
    fields: [],
  },
];

function installServer(): FakeServer {
  const server: FakeServer = {
    kinds: [...KINDS],
    sources: [
      {
        id: "s1",
        kind: "oanda",
        label: "OANDA",
        environment: "practice",
        enabled: true,
        status: "ok",
        hasSecret: true,
        updatedAt: 1,
        symbols: [],
      },
    ],
    proxies: [],
    bodies: [],
    calls: [],
    testResult: { ok: false, error: "OANDA 401 Unauthorized: no" },
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    const method = init.method ?? "GET";
    const text = typeof init.body === "string" ? init.body : "";
    const body = text ? (JSON.parse(text) as Record<string, unknown>) : {};
    if (text) server.bodies.push(body);
    server.calls.push(`${method} ${url}`);

    if (url.endsWith("/api/symbols")) {
      return json([
        { id: "EURUSD", name: "EURUSD", source: "oanda", market: "fx" },
        { id: "GBPUSD", name: "GBPUSD", source: "oanda", market: "fx" },
        { id: "ctrader:EURUSD", name: "EURUSD", source: "ctrader", market: "fx" },
      ]);
    }
    if (url.endsWith("/api/sources/kinds")) return json(server.kinds);
    // The Proxies section below the sources asks for its list; this suite does
    // not exercise it.
    if (url.endsWith("/api/proxies") && method === "GET") return json(server.proxies);
    if (url.endsWith("/api/sources") && method === "GET") return json(server.sources);
    if (url.endsWith("/api/sources") && method === "POST") {
      const created: FakeSource = {
        id: `s${server.sources.length + 1}`,
        kind: String(body.kind),
        label: String(body.label),
        environment: String(body.environment ?? ""),
        enabled: true,
        status: "new",
        hasSecret: Boolean(body.fields && Object.keys(body.fields as object).length > 0),
        updatedAt: 2,
        symbols: Array.isArray(body.symbols) ? (body.symbols as string[]) : [],
      };
      server.sources.push(created);
      return json(created);
    }
    const patched = url.match(/\/api\/sources\/([^/]+)$/);
    if (patched && method === "PATCH") {
      const row = server.sources.find((source) => source.id === patched[1]);
      if (!row) return json({ error: { message: "no such source" } }, 404);
      if (typeof body.label === "string") row.label = body.label;
      if (typeof body.enabled === "boolean") row.enabled = body.enabled;
      if (body.fields) row.hasSecret = Object.keys(body.fields as object).length > 0;
      if (Array.isArray(body.symbols)) row.symbols = body.symbols as string[];
      if (typeof body.fallbackDirect === "boolean") row.fallbackDirect = body.fallbackDirect;
      return json(row);
    }
    if (patched && method === "DELETE") {
      server.sources = server.sources.filter((source) => source.id !== patched[1]);
      return json({ ok: true });
    }
    const tested = url.match(/\/api\/proxies\/([^/]+)\/test$/);
    if (tested && method === "POST") {
      const row = server.proxies.find((proxy) => proxy.id === tested[1]);
      if (row) {
        row.lastTestAt = 3;
        row.lastTestError = server.testResult.ok ? "" : "connect";
      }
      return json(server.testResult);
    }
    if (url.endsWith("/test") && method === "POST") return json(server.testResult);
    return json({ error: { message: "not found" } }, 404);
  });
  vi.stubGlobal("fetch", fetchMock);
  return server;
}

describe("Settings → Sources", () => {
  beforeEach(() => {
    vi.unstubAllGlobals();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("lists what the server has and adds a public venue in one click", async () => {
    const server = installServer();
    render(<DataSourcesTab />);

    await screen.findByText("OANDA");
    expect(screen.getByText("ok")).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: /Binance/ }));

    await waitFor(() => expect(server.sources).toHaveLength(2));
    const created = server.bodies.find((body) => body.kind === "binance");
    expect(created).toMatchObject({ kind: "binance", label: "Binance" });
    expect(created?.fields).toBeUndefined();
    // No form was opened for a venue with nothing to enter.
    expect(screen.queryByLabelText("Label")).toBeNull();
    await screen.findByText("Binance", { selector: "span" });
  });

  it("shows the route, the proxy error and the last test, and toggles the fallback", async () => {
    const server = installServer();
    const row = server.sources[0];
    if (!row) throw new Error("the fixture has no source");
    row.status = "proxy_error";
    row.statusDetail = "connect";
    row.proxyName = "Global default — box (socks5h)";
    row.proxyUsed = "pxy-1";
    row.fallbackDirect = false;
    server.proxies.push({
      id: "pxy-1",
      name: "box",
      kind: "socks5h",
      host: "127.0.0.1",
      port: 1080,
      username: "",
      hasPassword: false,
      createdAt: 1,
      lastTestAt: 2,
      lastTestError: "auth",
    });
    render(<DataSourcesTab />);

    await screen.findByText("proxy error (connect)");
    expect(screen.getByText(/Global default — box \(socks5h\)/)).toBeTruthy();
    expect(screen.getByText(/last test: auth/)).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: /Toggle proxy fallback for OANDA/ }));
    await waitFor(() =>
      expect(server.bodies.some((body) => body.fallbackDirect === true)).toBe(true),
    );
  });

  it("a kind the server declares appears without a UI change", async () => {
    const server = installServer();
    server.kinds.push({
      id: "futures",
      label: "A brand new venue",
      help: "declared only on the server",
      environments: [],
      fields: [],
    });
    render(<DataSourcesTab />);

    await screen.findByRole("button", { name: /A brand new venue/ });
    await userEvent.click(screen.getByRole("button", { name: /A brand new venue/ }));
    await waitFor(() => expect(server.sources).toHaveLength(2));
    expect(server.sources[1]?.kind).toBe("futures");
  });

  it("a secret is typed once, never kept in the form and never echoed", async () => {
    const server = installServer();
    const secret = "sk-SECRET-never-shown-77";
    render(<DataSourcesTab />);
    await screen.findByText("OANDA");

    // The picker is the last button carrying the kind's label: the saved row
    // above it has the same text.
    const pick = () => screen.getAllByRole("button", { name: /OANDA v20/ }).at(-1)!;
    await userEvent.click(pick());
    const token = await screen.findByLabelText("API token");
    expect((token as HTMLInputElement).type).toBe("password");
    expect((token as HTMLInputElement).value).toBe("");

    await userEvent.type(token, secret);
    await userEvent.type(screen.getByLabelText("Account id"), "101-004-1-001");
    await userEvent.type(screen.getByLabelText("Label"), "Practice");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(server.sources).toHaveLength(2));
    const created = server.bodies.find((body) => body.kind === "oanda");
    expect(created?.fields).toEqual({ token: secret, account: "101-004-1-001" });
    // The form is gone with the value in it, and nothing on screen holds it.
    expect(screen.queryByLabelText("API token")).toBeNull();
    expect(document.body.textContent).not.toContain(secret);

    // Re-opening starts empty: the server never sends a stored value back.
    await userEvent.click(pick());
    const again = (await screen.findByLabelText("API token")) as HTMLInputElement;
    expect(again.value).toBe("");
  });

  it("takes the label from the user, not from the broker (50.8)", async () => {
    const server = installServer();
    render(<DataSourcesTab />);
    await screen.findByText("OANDA");

    await userEvent.click(screen.getAllByRole("button", { name: /OANDA v20/ }).at(-1)!);
    const label = (await screen.findByLabelText("Label")) as HTMLInputElement;
    // No broker is baked into the row: the field is empty and says what to type.
    expect(label.value).toBe("");
    expect(label.placeholder).toBe("e.g. Pepperstone demo, FTMO live");

    // A blank label cannot be saved.
    await userEvent.type(screen.getByLabelText("API token"), "tok");
    await userEvent.type(screen.getByLabelText("Account id"), "101-004-1-001");
    expect(
      (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled,
    ).toBe(true);

    await userEvent.type(label, "FTMO live");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(server.sources).toHaveLength(2));
    const created = server.bodies.find((body) => body.kind === "oanda");
    expect(created?.label).toBe("FTMO live");
  });

  it("a failed test shows the server's text, never the key", async () => {
    const server = installServer();
    const secret = "sk-SECRET-never-shown-88";
    server.testResult = { ok: false, error: "OANDA 401 Unauthorized: the token is wrong" };
    render(<DataSourcesTab />);
    await screen.findByText("OANDA");

    // Test reports the venue's own words and the row's status after it.
    await userEvent.click(screen.getByRole("button", { name: "Test OANDA" }));
    await waitFor(() =>
      expect(screen.getByText("OANDA 401 Unauthorized: the token is wrong")).toBeTruthy(),
    );

    // Replacing a key starts empty and the value never reaches the screen.
    await userEvent.click(screen.getByRole("button", { name: "Replace key for OANDA" }));
    const token = (await screen.findByLabelText("API token")) as HTMLInputElement;
    expect(token.value).toBe("");
    await userEvent.type(token, secret);
    await userEvent.type(screen.getByLabelText("Account id"), "101-004-1-001");
    await userEvent.type(screen.getByLabelText("Label"), "Practice");
    await userEvent.click(screen.getByRole("button", { name: "Replace key" }));

    await waitFor(() => expect(server.sources[0]?.hasSecret).toBe(true));
    const replaced = server.bodies.filter((body) => body.fields);
    expect(replaced.at(-1)?.fields).toEqual({ token: secret, account: "101-004-1-001" });
    expect(document.body.textContent).not.toContain(secret);
  });

  it("a source keeps its own symbol list (50.9)", async () => {
    const server = installServer();
    render(<DataSourcesTab />);
    await screen.findByText("OANDA");

    await userEvent.click(screen.getAllByRole("button", { name: /OANDA v20/ }).at(-1)!);
    const search = await screen.findByLabelText("Symbol search");
    // Nothing picked: the feed's defaults, not a stored empty list.
    expect(screen.getByText(/the feed's defaults/)).toBeTruthy();

    await userEvent.type(search, "GBP");
    await userEvent.click(await screen.findByRole("button", { name: "Add GBPUSD" }));
    expect(screen.getByRole("button", { name: "Remove GBPUSD" })).toBeTruthy();

    await userEvent.type(screen.getByLabelText("API token"), "tok");
    await userEvent.type(screen.getByLabelText("Account id"), "101-004-1-001");
    await userEvent.type(screen.getByLabelText("Label"), "Practice");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(server.sources).toHaveLength(2));
    const created = server.bodies.find((body) => body.kind === "oanda");
    expect(created?.symbols).toEqual(["GBPUSD"]);
  });

  it("disables and deletes a row", async () => {
    const server = installServer();
    render(<DataSourcesTab />);
    await screen.findByText("OANDA");

    await userEvent.click(screen.getByRole("button", { name: "Disable" }));
    await waitFor(() => expect(server.sources[0]?.enabled).toBe(false));
    await screen.findByText(/disabled/);

    await userEvent.click(screen.getByRole("button", { name: "Delete OANDA" }));
    await waitFor(() => expect(server.sources).toHaveLength(0));
    await screen.findByText("No source yet.");
  });
});

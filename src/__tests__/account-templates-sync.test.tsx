import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useChartDrawings } from "@/hooks/useChartDrawings";
import { settingsSync } from "@/lib/settings-sync";
import { safeStorage } from "@/lib/safe-storage";
import { startOcdSync, type OcdSync } from "@/ocd/sync";
import { useChartTemplates } from "@/pages/trading/chart-templates";
import { useDrawingTemplates } from "@/pages/trading/drawingStyles";
import { api } from "@/services/api";

/**
 * 69.6: drawings and templates follow the account. A change made on another
 * client reaches this one as a `{"t":"kv"}` event on the socket, and the open
 * view reloads from the store instead of waiting for the next page load.
 */

class FakeSocket {
  static last: FakeSocket | null = null;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;
  onerror: (() => void) | null = null;
  readyState = 1;
  constructor(public url: string) {
    FakeSocket.last = this;
  }
  addEventListener() {}
  send() {}
  close() {}
}

describe("drawings and templates on the socket", () => {
  let sync: OcdSync | null = null;

  afterEach(() => {
    sync?.stop();
    vi.useRealTimers();
    vi.unstubAllEnvs();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    safeStorage.removeItem("oc_chart_templates");
    // The settings singleton is module scope: a document cached here would
    // make the next test's waitFor pass on this one's state.
    safeStorage.removeItem("oc_settings_cache_v1");
  });

  /** The server answers the key pull with `value`; the socket is a stub. */
  async function started(value: string) {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input.toString();
        const method = init?.method ?? "GET";
        if (method === "GET" && url.includes("/api/kv?")) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        if (url.includes("/api/settings/layouts")) {
          return new Response(JSON.stringify({ rev: 1, doc: { active: "desk" } }), {
            status: 200,
          });
        }
        if (method === "GET") {
          const key = decodeURIComponent(url.split("/api/kv/")[1] ?? "");
          return new Response(JSON.stringify({ key, value, rev: 2 }), { status: 200 });
        }
        return new Response(JSON.stringify({ rev: 3 }), { status: 200 });
      }),
    );
    sync = startOcdSync("http://ocd.test");
    await sync.ready;
  }

  it("a drawing made on another client arrives after the event", async () => {
    await started("");
    const list = vi.spyOn(api.chartDrawings, "list").mockResolvedValueOnce([]);
    const { result } = renderHook(() => useChartDrawings("EURUSD", "1m"));
    await waitFor(() => expect(list).toHaveBeenCalled());

    list.mockResolvedValue([
      { id: "from-other-device", type: "horizontal", price: 1.1, color: "#2196F3" },
    ]);
    act(() => {
      FakeSocket.last?.onmessage?.({
        data: JSON.stringify({ t: "kv", key: "oc_drawings_EURUSD", rev: 2 }),
      });
    });

    await waitFor(() =>
      expect(result.current.drawings.map((d) => d.id)).toEqual(["from-other-device"]),
    );
  });

  it("a chart template saved on another client appears after the event", async () => {
    const template = {
      id: "tpl-1",
      name: "Breakout",
      layoutType: "SINGLE",
      isDefault: false,
      panels: [],
      updatedAt: "2026-12-15T00:00:00.000Z",
    };
    await started(JSON.stringify([template]));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    const { result } = renderHook(() => useChartTemplates(), { wrapper });
    await waitFor(() => expect(result.current.templates).toHaveLength(0));

    act(() => {
      FakeSocket.last?.onmessage?.({
        data: JSON.stringify({ t: "kv", key: "oc_chart_templates", rev: 2 }),
      });
    });

    await waitFor(() => expect(result.current.templates.map((t) => t.name)).toEqual(["Breakout"]));
  });

  it("a settings.changed event fetches the document", async () => {
    await started("");
    const fetchMock = vi.mocked(fetch);
    fetchMock.mockClear();

    act(() => {
      FakeSocket.last?.onmessage?.({
        data: JSON.stringify({ t: "settings.changed", ns: "layouts", rev: 1 }),
      });
    });

    await waitFor(() => expect(settingsSync.cached("layouts")?.doc).toEqual({ active: "desk" }));
    expect(
      fetchMock.mock.calls.some(([url]) => String(url).includes("/api/settings/layouts")),
      "the event must make the device fetch that namespace",
    ).toBe(true);
  });

  it("drawing style templates saved on another client arrive after the event", async () => {
    const prefs = { drawingTemplates: JSON.stringify([{ name: "Bold", style: {} }]) };
    await started(JSON.stringify(prefs));
    const { result } = renderHook(() => useDrawingTemplates());
    expect(result.current).toEqual([]);

    act(() => {
      FakeSocket.last?.onmessage?.({
        data: JSON.stringify({ t: "kv", key: "trader_prefs", rev: 2 }),
      });
    });

    await waitFor(() => expect(result.current.map((t) => t.name)).toEqual(["Bold"]));
  });
});

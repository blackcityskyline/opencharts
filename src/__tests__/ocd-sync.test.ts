import { afterEach, describe, expect, it, vi } from "vitest";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import { safeStorage } from "@/lib/safe-storage";
import { onKvChange, startOcdSync } from "@/ocd/sync";

class FakeSocket {
  static last: FakeSocket | null = null;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;

  constructor(readonly url: string) {
    FakeSocket.last = this;
  }

  close(): void {}
}

interface Call {
  url: string;
  method: string;
  body?: string;
}

let stop: (() => void) | undefined;
let restore: (() => void) | undefined;

afterEach(() => {
  stop?.();
  stop = undefined;
  restore?.();
  restore = undefined;
  vi.unstubAllGlobals();
  localStorage.clear();
});

function stubServer(calls: Call[]): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      calls.push({ url, method: init?.method ?? "GET", body: init?.body as string | undefined });
      const body = (init?.method ?? "GET") === "GET" ? [] : { rev: 1 };
      return new Response(JSON.stringify(body), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }),
  );
}

async function flush(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("ocd live sync", () => {
  it("uploads the device's keys once when the server is empty", async () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const calls: Call[] = [];
    stubServer(calls);
    safeStorage.setItem("oc_indicators", "[]");
    safeStorage.setItem("watchlist_favorites", '["EURUSD"]');
    safeStorage.setItem("tf_EURUSD", "15m");

    stop = startOcdSync("http://ocd.test");
    FakeSocket.last?.onopen?.();
    await flush();
    await flush();

    const puts = calls.filter((call) => call.method === "PUT");
    expect(puts.map((call) => decodeURIComponent(call.url.split("/api/kv/")[1] ?? ""))).toEqual([
      "oc_indicators",
      "watchlist_favorites",
    ]);
    expect(localStorage.getItem("ocd.uploaded")).toBe("1");

    // A second connection does not upload again.
    calls.length = 0;
    stop();
    stop = startOcdSync("http://ocd.test");
    FakeSocket.last?.onopen?.();
    await flush();
    await flush();
    expect(calls.filter((call) => call.method === "PUT")).toHaveLength(0);
  });

  it("publishes a key only when the server value differs", async () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    stubServer([]);
    restore = setAdapter({
      ...createDemoAdapter(),
      storage: {
        get: async () => "remote",
        set: async () => {},
        remove: async () => {},
      },
    });
    safeStorage.setItem("oc_indicators", "stale");
    const seen: string[] = [];
    const off = onKvChange((key) => seen.push(key));

    stop = startOcdSync("http://ocd.test");
    FakeSocket.last?.onmessage?.({ data: JSON.stringify({ t: "kv", key: "oc_indicators", rev: 2 }) });
    await flush();

    expect(seen).toEqual(["oc_indicators"]);
    expect(safeStorage.getItem("oc_indicators")).toBe("remote");

    // Same value as the cache: this tab's own write, no reload.
    FakeSocket.last?.onmessage?.({ data: JSON.stringify({ t: "kv", key: "oc_indicators", rev: 3 }) });
    await flush();
    expect(seen).toEqual(["oc_indicators"]);
    off();
  });
});

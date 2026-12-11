import { afterEach, describe, expect, it, vi } from "vitest";
import { createDemoAdapter } from "@/adapter/demo";
import { setAdapter } from "@/adapter/registry";
import { safeStorage } from "@/lib/safe-storage";
import { onKvChange, onOcdTrade, startOcdSync, type OcdSync } from "@/ocd/sync";
import { onSessionExpired } from "@/ocd/session";

class FakeSocket {
  static last: FakeSocket | null = null;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;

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

let sync: OcdSync | undefined;
let restore: (() => void) | undefined;

afterEach(() => {
  sync?.stop();
  vi.useRealTimers();
  sync = undefined;
  restore?.();
  restore = undefined;
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  localStorage.clear();
});

function stubServer(calls: Call[]): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input.toString();
      calls.push({ url, method: init?.method ?? "GET", body: init?.body as string | undefined });
      const method = init?.method ?? "GET";
      if (method === "GET" && url.includes("/api/kv?")) {
        return new Response(JSON.stringify([]), { status: 200 });
      }
      // A single-key read is the driver's copy of the server record.
      const body =
        method === "GET"
          ? { key: "oc_indicators", value: "remote", rev: 2, updatedAt: 0 }
          : { rev: 1 };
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

    sync = startOcdSync("http://ocd.test");
    await sync.ready;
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
    sync.stop();
    sync = startOcdSync("http://ocd.test");
    await sync.ready;
    FakeSocket.last?.onopen?.();
    await flush();
    await flush();
    expect(calls.filter((call) => call.method === "PUT")).toHaveLength(0);
  });

  it("publishes a key only when the server value differs", async () => {
    vi.stubEnv("VITE_OCD", "1");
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

    sync = startOcdSync("http://ocd.test");
    await sync.ready;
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

  it("forwards a paper trade from the socket", async () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    stubServer([]);
    const seen: string[] = [];
    const off = onOcdTrade((trade) => seen.push(trade.account));

    sync = startOcdSync("http://ocd.test");
    await sync.ready;
    FakeSocket.last?.onmessage?.({
      data: JSON.stringify({ t: "trade", account: "a1", event: { t: "fill" } }),
    });
    // A trade without an account is not a lab trade and is dropped.
    FakeSocket.last?.onmessage?.({ data: JSON.stringify({ t: "trade" }) });

    expect(seen).toEqual(["a1"]);
    off();
  });

  it("a pull does not tell subscribers to rewrite unchanged keys", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal("WebSocket", FakeSocket);
    // The server has the key and the cache already matches it.
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input.toString();
        const method = init?.method ?? "GET";
        if (method === "GET" && url.includes("/api/kv?")) {
          return new Response(JSON.stringify([{ key: "oc_indicators" }]), { status: 200 });
        }
        if (method === "GET") {
          return new Response(
            JSON.stringify({ key: "oc_indicators", value: "remote", rev: 2, updatedAt: 0 }),
            { status: 200 },
          );
        }
        return new Response(JSON.stringify({ rev: 3 }), { status: 200 });
      }),
    );
    safeStorage.setItem("oc_indicators", "remote");
    const seen: string[] = [];
    const off = onKvChange((key) => seen.push(key));

    sync = startOcdSync("http://ocd.test");
    await sync.ready;
    FakeSocket.last?.onopen?.();
    await flush();
    await flush();

    // Unchanged values caused a subscriber state update, which rewrote the key
    // and raced another write into a 409 on every reconnect (28.6).
    expect(seen).toEqual([]);
    off();
  });

  it("a 4401 close reports the session as gone and stops retrying", async () => {
    vi.stubEnv("VITE_OCD", "1");
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify([]), { status: 200 })),
    );
    let expired = 0;
    const off = onSessionExpired(() => {
      expired += 1;
    });

    vi.useFakeTimers();
    sync = startOcdSync("http://ocd.test");
    await sync.ready;
    const opened = FakeSocket.last;
    opened?.onclose?.({ code: 4401 });

    expect(expired).toBe(1);
    // No reconnect timer was armed: even after the 3 s retry window the same
    // (closed) socket is the last one created. Reconnecting would loop forever
    // against a dead session.
    vi.advanceTimersByTime(10_000);
    expect(FakeSocket.last).toBe(opened);
    off();
  });

  it("first login uploads only keys the server does not have", async () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const calls: Call[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input.toString();
        const method = init?.method ?? "GET";
        calls.push({ url, method, body: init?.body as string | undefined });
        if (method === "GET" && url.includes("/api/kv?")) {
          return new Response(JSON.stringify([{ key: "oc_indicators" }]), { status: 200 });
        }
        if (method === "GET") {
          return new Response(JSON.stringify({ key: "oc_indicators", value: "from-server", rev: 2 }), {
            status: 200,
          });
        }
        return new Response(JSON.stringify({ rev: 1 }), { status: 200 });
      }),
    );
    safeStorage.setItem("oc_indicators", "stale-local");
    safeStorage.setItem("oc_drawings_EURUSD", JSON.stringify([{ id: "b" }]));

    const handle = startOcdSync("http://ocd.test");
    sync = handle;
    await handle.ready;

    const puts = calls
      .filter((call) => call.method === "PUT")
      .map((call) => decodeURIComponent(call.url.split("/api/kv/")[1] ?? ""));
    // `oc_indicators` exists on the server, so the stale local copy stays home.
    expect(puts).toEqual(["oc_drawings_EURUSD"]);
  });
});

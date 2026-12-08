import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { runAdapterConformance } from "@/adapter/conformance";
import type { OpenChartsAdapter, StorageDriver } from "@/adapter/types";
import type { Candle, Symbol } from "@/services/schemas";
import { createOcdStorage, forgetMissing } from "../../examples/ocd-adapter/ocd-storage.ts";
import tombstoneConflict from "../../server/fixtures/kv-tombstone-409.json";

interface Saved {
  value: string;
  rev: number;
}

const server = {
  records: new Map<string, Saved>(),
  fail: false,
  deletes: [] as Array<Record<string, unknown>>,
  conflict: null as unknown,
};

function reply(status: number, body?: unknown): Response {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

function stubFetch(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      if (server.fail) throw new TypeError("network down");
      const requestUrl = new URL(
        typeof input === "string" ? input : input.toString(),
        "http://ocd.test",
      );
      const key = decodeURIComponent(requestUrl.pathname.replace(/^\/api\/kv\//, ""));
      const method = init?.method ?? "GET";

      if (method === "GET") {
        const saved = server.records.get(key);
        return saved
          ? reply(200, { key, value: saved.value, rev: saved.rev, updatedAt: 0 })
          : reply(404, { error: { code: "not_found", message: "no such key" } });
      }

      if (method === "PUT") {
        if (server.conflict != null) {
          const payload = server.conflict;
          server.conflict = null;
          return reply(409, payload);
        }
        const body = JSON.parse(String(init?.body ?? "{}")) as {
          value: string;
          baseRev?: number;
        };
        const saved = server.records.get(key);
        if (saved && body.baseRev != null && body.baseRev !== saved.rev) {
          return reply(409, {
            error: { code: "conflict", message: "baseRev is stale" },
            current: { key, value: saved.value, rev: saved.rev, updatedAt: 0 },
          });
        }
        if (!saved && body.baseRev != null) {
          return reply(409, {
            error: { code: "conflict", message: "key does not exist" },
            current: null,
          });
        }
        const rev = (saved?.rev ?? 0) + 1;
        server.records.set(key, { value: body.value, rev });
        return reply(200, { rev });
      }

      if (method === "DELETE") {
        server.deletes.push(
          JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>,
        );
        if (!server.records.delete(key)) {
          return reply(404, { error: { code: "not_found", message: "no such key" } });
        }
        return reply(204);
      }

      return reply(405);
    }),
  );
}

beforeEach(() => {
  localStorage.clear();
  server.records = new Map();
  server.fail = false;
  server.deletes = [];
  server.conflict = null;
  stubFetch();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const SYMBOL: Symbol = {
  id: "EURUSD",
  name: "EURUSD",
  displayName: "EUR/USD",
  category: "fx",
  contractSize: 100_000,
  tickSize: 0.0001,
  tickValue: 10,
  marginPercent: 1,
  maxLeverage: 100,
  commission: 0,
  swapLong: 0,
  swapShort: 0,
  tradingHoursStart: null,
  tradingHoursEnd: null,
  isActive: true,
};

function stubAdapter(storage: StorageDriver): OpenChartsAdapter {
  const start = Math.floor(Date.now() / 1000) - 200 * 60;
  const candles: Candle[] = Array.from({ length: 200 }, (_, index) => ({
    time: start + index * 60,
    open: 1,
    high: 1.1,
    low: 0.9,
    close: 1,
    volume: 1,
  }));
  return {
    name: "ocd",
    marketData: {
      getSymbols: async () => [SYMBOL],
      getCandles: async ({ limit = 200, toMs }) => {
        const before = toMs == null ? candles : candles.filter((c) => c.time * 1000 < toMs);
        return before.slice(-limit);
      },
      subscribe: () => () => {},
    },
    storage,
  };
}

// The storage half of this suite is what 18.3 is held to; the market-data
// half runs against the stub above so the shared suite can be used verbatim.
runAdapterConformance(
  "ocd-storage",
  () => stubAdapter(createOcdStorage("http://ocd.test")),
  { tickTimeoutMs: 5 },
);

describe("ocd storage driver", () => {
  it("merges drawing lists by id when the server moved on", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_drawings_EURUSD";
    server.records.set(key, {
      value: JSON.stringify([{ id: "a", v: 1 }, { id: "b", v: 1 }]),
      rev: 1,
    });
    await storage.get(key); // remember rev 1
    // Another device writes after that read.
    server.records.set(key, {
      value: JSON.stringify([{ id: "a", v: 1 }, { id: "b", v: 1 }]),
      rev: 2,
    });

    // The client writes the whole list; an omitted id is a deletion (23.7).
    await storage.set(
      key,
      JSON.stringify([{ id: "a", v: 1 }, { id: "b", v: 2 }, { id: "c", v: 1 }]),
    );

    const saved = server.records.get(key);
    expect(JSON.parse(saved!.value)).toEqual([
      { id: "a", v: 1 },
      { id: "b", v: 2 },
      { id: "c", v: 1 },
    ]);
    expect(saved!.rev).toBe(3);
  });

  it("keeps a row another device added during a 409 merge", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_drawings_EURUSD";
    server.records.set(key, { value: JSON.stringify([{ id: "a" }]), rev: 1 });
    await storage.get(key); // remember rev 1
    // Another device adds `d` after that read.
    server.records.set(key, {
      value: JSON.stringify([{ id: "a" }, { id: "d" }]),
      rev: 2,
    });

    // This device only knows `a` and adds `b`.
    await storage.set(key, JSON.stringify([{ id: "a" }, { id: "b" }]));

    expect(JSON.parse(server.records.get(key)!.value)).toEqual([
      { id: "a" },
      { id: "d" },
      { id: "b" },
    ]);
    expect(server.records.get(key)!.rev).toBe(3);
  });

  it("asks once about a key the server does not have", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const fetches = vi.mocked(fetch);
    const before = fetches.mock.calls.length;

    // The diagnosis recorded 377 GETs for `trader_prefs` in 60 s, all 404:
    // every render asked again (docs/diagnostics/2026-12-07-ui.md, 28.6).
    for (let index = 0; index < 100; index += 1) {
      expect(await storage.get("oc_never_seen")).toBeNull();
    }
    expect(fetches.mock.calls.length - before).toBe(1);

    // A kv event (or a local write) says the key may exist now.
    forgetMissing("oc_never_seen");
    await storage.get("oc_never_seen");
    expect(fetches.mock.calls.length - before).toBe(2);
  });

  it("queues a write the network refused and flushes it later", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_templates";
    server.fail = true;
    await storage.set(key, "offline-value");
    expect(JSON.parse(localStorage.getItem("ocd.queue") ?? "[]")).toHaveLength(1);

    server.fail = false;
    expect(await storage.get(key)).toBe("offline-value");
    expect(server.records.get(key)?.value).toBe("offline-value");
    expect(JSON.parse(localStorage.getItem("ocd.queue") ?? "[]")).toHaveLength(0);
  });

  it("a new device does not overwrite a key the server already has", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_indicators";
    server.records.set(key, { value: "from-device-a", rev: 4 });
    // Device B has a stale copy and no rev (it never pulled this key).
    localStorage.setItem("oc_indicators", "stale-device-b");

    await storage.set(key, "stale-device-b");

    expect(server.records.get(key)).toEqual({ value: "from-device-a", rev: 4 });
    expect(await storage.get(key)).toBe("from-device-a");
  });

  it("a new device uploads the drawings the server lacks, server ids win", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_drawings_EURUSD";
    server.records.set(key, { value: JSON.stringify([{ id: "a", v: 1 }]), rev: 2 });

    await storage.set(
      key,
      JSON.stringify([{ id: "b", v: 1 }, { id: "a", v: 9 }]),
    );

    const saved = server.records.get(key);
    expect(JSON.parse(saved!.value)).toEqual([
      { id: "a", v: 1 },
      { id: "b", v: 1 },
    ]);
    expect(saved!.rev).toBe(3);
  });

  it("a newer offline write replaces the queued one", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_templates";
    server.fail = true;
    await storage.set(key, "v1");
    await storage.set(key, "v2");
    expect(JSON.parse(localStorage.getItem("ocd.queue") ?? "[]")).toHaveLength(1);

    server.fail = false;
    expect(await storage.get(key)).toBe("v2");
    expect(server.records.get(key)?.value).toBe("v2");
  });

  it("a successful online write drops the older queued one", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_templates";

    // The server is offline: v1 only reaches the queue.
    server.fail = true;
    await storage.set(key, "v1");
    expect(JSON.parse(localStorage.getItem("ocd.queue") ?? "[]")).toHaveLength(1);

    // Back online, the newer value is written straight through.
    server.fail = false;
    await storage.set(key, "v2");
    expect(server.records.get(key)?.value).toBe("v2");

    // Reading flushes the queue; the stale v1 must not land after v2.
    expect(await storage.get(key)).toBe("v2");
    expect(server.records.get(key)?.value).toBe("v2");
  });

  it("a remove carries the last seen revision", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_tmp";
    server.records.set(key, { value: "v", rev: 4 });
    await storage.get(key); // remember rev 4

    await storage.remove(key);

    expect(server.records.has(key)).toBe(false);
    expect(server.deletes.at(-1)).toEqual({ baseRev: 4 });
  });

  it("retries as a create when the server deleted the key", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_templates";
    server.records.set(key, { value: "old", rev: 1 });
    await storage.get(key); // remember rev 1
    server.records.delete(key); // another device removed it

    await storage.set(key, "new");

    expect(server.records.get(key)?.value).toBe("new");
    expect(JSON.parse(localStorage.getItem("ocd.queue") ?? "[]")).toHaveLength(0);
  });

  it("keeps a locally deleted drawing out of a conflict merge", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_drawings_EURUSD";
    const both = JSON.stringify([{ id: "a" }, { id: "b" }]);
    server.records.set(key, { value: both, rev: 1 });
    await storage.get(key); // cache and rev 1

    // Another device writes after that read, still holding the drawing.
    server.records.set(key, { value: both, rev: 2 });

    await storage.set(key, JSON.stringify([{ id: "a" }]));

    expect(JSON.parse(server.records.get(key)!.value)).toEqual([{ id: "a" }]);
  });

  it("a tombstoned-key conflict clears the stale rev and recreates", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_templates";
    server.records.set(key, { value: "old", rev: 4 });
    await storage.get(key); // remember rev 4
    server.records.delete(key); // another device deleted it
    // The exact 409 body the server sends for a deleted key.
    server.conflict = tombstoneConflict;

    await storage.set(key, "new");

    // The retry was a create, not another PUT with the dead rev.
    expect(server.records.get(key)).toEqual({ value: "new", rev: 1 });
  });

  it("a stale read cannot undo a newer write", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_indicators";
    await storage.set(key, "new");
    expect(server.records.get(key)?.rev).toBe(1);

    // A GET that started before the write answers afterwards with the old body.
    server.records.set(key, { value: "old", rev: 0 });
    expect(await storage.get(key)).toBe("new");
  });

  it("serves the cache when the server is unreachable", async () => {
    const storage = createOcdStorage("http://ocd.test");
    const key = "oc_indicators";
    await storage.set(key, "cached");
    server.fail = true;
    expect(await storage.get(key)).toBe("cached");
  });
});

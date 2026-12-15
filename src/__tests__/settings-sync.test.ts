import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SettingsSync,
  StaleRevError,
  type SettingsTransport,
  type SyncStorage,
} from "@/lib/settings-sync.ts";

class MemoryStorage implements SyncStorage {
  private map = new Map<string, string>();
  getItem(key: string): string | null {
    return this.map.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.map.set(key, value);
  }
  removeItem(key: string): void {
    this.map.delete(key);
  }
}

/** An in-memory `/api/settings` with the server's rev semantics. */
class FakeServer implements SettingsTransport {
  docs = new Map<string, { rev: number; doc: unknown }>();
  puts = 0;
  offline = false;

  async get(ns: string) {
    if (this.offline) throw new Error("offline");
    const found = this.docs.get(ns);
    return found ? { rev: found.rev, doc: found.doc } : null;
  }

  async put(ns: string, doc: unknown, baseRev: number | null): Promise<number> {
    this.puts += 1;
    if (this.offline) throw new Error("offline");
    const current = this.docs.get(ns);
    if (baseRev !== null && (!current || current.rev !== baseRev)) {
      throw new StaleRevError(current?.rev ?? 0, current?.doc);
    }
    const rev = (current?.rev ?? 0) + 1;
    this.docs.set(ns, { rev, doc });
    return rev;
  }
}

const legacyLayouts = {
  ns: "layouts",
  legacyKey: "oc_chart_layouts",
  readLegacy: (storage: SyncStorage) => {
    const raw = storage.getItem("oc_chart_layouts");
    return raw ? JSON.parse(raw) : undefined;
  },
  writeLegacy: (storage: SyncStorage, doc: unknown) => {
    storage.setItem("oc_chart_layouts", JSON.stringify(doc));
  },
};

describe("settings sync (69.5)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("imports a legacy value exactly once, then the server wins", async () => {
    const storage = new MemoryStorage();
    storage.setItem("oc_chart_layouts", JSON.stringify({ active: "desk", layouts: [] }));
    const server = new FakeServer();
    const sync = new SettingsSync(server, storage);

    await sync.bootstrap([legacyLayouts]);
    expect(server.puts).toBe(1);
    expect(server.docs.get("layouts")?.doc).toEqual({ active: "desk", layouts: [] });
    expect(sync.cached("layouts")?.rev).toBe(1);

    // A second device session on the same storage must not re-import, even
    // after the local legacy value changes again.
    storage.setItem("oc_chart_layouts", JSON.stringify({ active: "changed-locally" }));
    const again = new SettingsSync(server, storage);
    await again.bootstrap([legacyLayouts]);
    expect(server.puts).toBe(1);
    // The server's document is written back over the legacy key.
    expect(JSON.parse(storage.getItem("oc_chart_layouts")!)).toEqual({
      active: "desk",
      layouts: [],
    });
  });

  it("renders from the cache on an offline start", async () => {
    const storage = new MemoryStorage();
    const server = new FakeServer();
    server.docs.set("layouts", { rev: 7, doc: { layout: "desk" } });
    const online = new SettingsSync(server, storage);
    await online.bootstrap([legacyLayouts]);
    expect(online.cached("layouts")?.rev).toBe(7);

    // A fresh instance with a dead transport still yields the cached doc,
    // and feeds it back to the legacy key.
    server.offline = true;
    storage.setItem("oc_chart_layouts", JSON.stringify({ stale: true }));
    const offline = new SettingsSync(server, storage);
    await offline.bootstrap([legacyLayouts]);
    expect(offline.cached("layouts")).toEqual({ rev: 7, doc: { layout: "desk" } });
    expect(JSON.parse(storage.getItem("oc_chart_layouts")!)).toEqual({ layout: "desk" });
  });

  it("merges per key on a stale rev instead of overwriting", async () => {
    const storage = new MemoryStorage();
    const server = new FakeServer();
    const sync = new SettingsSync(server, storage);
    await sync.bootstrap([]);
    sync.save("theme", { mode: "dark", font: "mono" });
    await vi.advanceTimersByTimeAsync(300);
    expect(server.docs.get("theme")?.rev).toBe(1);

    // Another writer moves the document forward under us.
    server.docs.set("theme", { rev: 5, doc: { mode: "dark", font: "server", extra: 1 } });
    sync.save("theme", { mode: "light" });
    await vi.advanceTimersByTimeAsync(300);

    // Our changed key wins; the keys we never touched keep the server's.
    expect(server.docs.get("theme")).toEqual({
      rev: 6,
      doc: { mode: "light", font: "server", extra: 1 },
    });
    expect(sync.cached("theme")?.doc).toEqual({ mode: "light", font: "server", extra: 1 });
  });

  it("does not burn the import flag on an offline first run", async () => {
    const storage = new MemoryStorage();
    storage.setItem("oc_chart_layouts", JSON.stringify({ active: "desk" }));
    const server = new FakeServer();
    server.offline = true;
    const dead = new SettingsSync(server, storage);
    await dead.bootstrap([legacyLayouts]);
    expect(storage.getItem("oc_settings_imported_v1")).toBeNull();
    expect(server.puts).toBe(0);

    // Back online, the same storage imports for real.
    server.offline = false;
    const back = new SettingsSync(server, storage);
    await back.bootstrap([legacyLayouts]);
    expect(server.puts).toBe(1);
    expect(storage.getItem("oc_settings_imported_v1")).toBe("1");
  });

  it("updates the cache optimistically so a reload cannot lose the edit", async () => {
    const storage = new MemoryStorage();
    const server = new FakeServer();
    server.offline = true;
    const sync = new SettingsSync(server, storage);
    sync.save("theme", { mode: "light" });
    expect(sync.cached("theme")?.doc).toEqual({ mode: "light" });
    await vi.advanceTimersByTimeAsync(300);
    // The PUT failed offline; the cache still holds the edit for the reload.
    expect(sync.cached("theme")?.doc).toEqual({ mode: "light" });
  });

  it("coalesces a burst of saves into one write", async () => {
    const storage = new MemoryStorage();
    const server = new FakeServer();
    const sync = new SettingsSync(server, storage);
    await sync.bootstrap([]);
    sync.save("panels", { a: 1 });
    sync.save("panels", { a: 2 });
    sync.save("panels", { a: 3 });
    await vi.advanceTimersByTimeAsync(300);
    expect(server.puts).toBe(1);
    expect(server.docs.get("panels")?.doc).toEqual({ a: 3 });
  });
});

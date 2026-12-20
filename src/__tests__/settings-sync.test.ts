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
    // The local document still carries the untouched `font` key; only `mode`
    // changed here.
    sync.save("theme", { mode: "light", font: "mono" });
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

  it("a device converges on the event and a closed one catches up", async () => {
    const server = new FakeServer();
    const a = new SettingsSync(server, new MemoryStorage());
    const bStorage = new MemoryStorage();
    const b = new SettingsSync(server, bStorage);
    await a.bootstrap([legacyLayouts]);
    await b.bootstrap([legacyLayouts]);

    // A writes; the server pushes `settings.changed {ns, rev}` to B.
    a.save("layouts", { active: "desk" });
    await vi.advanceTimersByTimeAsync(300);
    const seen: string[] = [];
    const off = b.onSettingsChange((ns) => seen.push(ns));
    await b.refresh("layouts");
    off();

    expect(seen).toEqual(["layouts"]);
    expect(b.cached("layouts")?.doc).toEqual({ active: "desk" });
    expect(b.cached("layouts")?.rev).toBe(server.docs.get("layouts")?.rev);
    // The legacy key is rewritten, so synchronous readers see the new copy.
    expect(JSON.parse(bStorage.getItem("oc_chart_layouts") ?? "null")).toEqual({ active: "desk" });

    // A client that was closed during the write catches up at start.
    const closed = new SettingsSync(server, new MemoryStorage());
    await closed.bootstrap([legacyLayouts]);
    expect(closed.cached("layouts")?.doc).toEqual({ active: "desk" });
  });

  it("a refresh reads and never writes", async () => {
    const server = new FakeServer();
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.bootstrap([legacyLayouts]);
    server.docs.set("layouts", { rev: 5, doc: { active: "other" } });
    const puts = server.puts;

    await sync.refresh("layouts");

    expect(server.puts).toBe(puts);
    expect(sync.cached("layouts")).toEqual({ rev: 5, doc: { active: "other" } });

    // A late event carrying an older rev changes nothing.
    server.docs.set("layouts", { rev: 4, doc: { active: "stale" } });
    await sync.refresh("layouts");
    expect(sync.cached("layouts")?.doc).toEqual({ active: "other" });
  });

  it("a remote delete removes the document and its legacy key", async () => {
    const server = new FakeServer();
    const storage = new MemoryStorage();
    const sync = new SettingsSync(server, storage);
    server.docs.set("layouts", { rev: 1, doc: { active: "desk" } });
    await sync.bootstrap([legacyLayouts]);
    expect(storage.getItem("oc_chart_layouts")).toContain("desk");

    const seen: string[] = [];
    const off = sync.onSettingsChange((ns) => seen.push(ns));
    server.docs.delete("layouts");
    await sync.refresh("layouts");
    off();

    expect(seen).toEqual(["layouts"]);
    expect(sync.cached("layouts")).toBeUndefined();
    expect(storage.getItem("oc_chart_layouts")).toBe("null");
  });

  it("a document this device could not send is merged, not overwritten", async () => {
    const server = new FakeServer();
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.bootstrap([legacyLayouts]);

    // Offline edit: the PUT fails and the local copy is marked unsent.
    server.offline = true;
    sync.save("layouts", { active: "local" });
    await vi.advanceTimersByTimeAsync(300);
    server.offline = false;
    // The other device wrote meanwhile.
    server.docs.set("layouts", { rev: 7, doc: { active: "remote", zen: true } });

    await sync.refresh("layouts");

    const cached = sync.cached("layouts");
    expect(cached?.doc).toEqual({ active: "local", zen: true });
    expect(server.docs.get("layouts")?.doc).toEqual({ active: "local", zen: true });
  });

  it("does not resurrect a key another device deleted", async () => {
    const server = new FakeServer();
    server.docs.set("theme", { rev: 1, doc: { mode: "dark", font: "mono" } });
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.refresh("theme");

    // This device changes one key while the other device deletes another.
    sync.save("theme", { mode: "light", font: "mono" });
    server.docs.set("theme", { rev: 5, doc: { mode: "dark" } });
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("theme")).toEqual({ rev: 6, doc: { mode: "light" } });
    expect(sync.cached("theme")?.doc).toEqual({ mode: "light" });
  });

  it("keeps a key deleted here deleted when the server only touched another key", async () => {
    const server = new FakeServer();
    server.docs.set("theme", { rev: 1, doc: { mode: "dark", font: "mono" } });
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.refresh("theme");

    sync.save("theme", { mode: "dark" });
    server.docs.set("theme", { rev: 5, doc: { mode: "dark", font: "mono", extra: 1 } });
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("theme")).toEqual({ rev: 6, doc: { mode: "dark", extra: 1 } });
  });

  it("keeps this device's value on a real conflict and logs the loss", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const server = new FakeServer();
      server.docs.set("theme", { rev: 1, doc: { mode: "dark", font: "mono" } });
      const sync = new SettingsSync(server, new MemoryStorage());
      await sync.refresh("theme");

      sync.save("theme", { mode: "local", font: "mono" });
      server.docs.set("theme", { rev: 5, doc: { mode: "server", font: "mono" } });
      await vi.advanceTimersByTimeAsync(300);

      expect(server.docs.get("theme")?.doc).toEqual({ mode: "local", font: "mono" });
      expect(warn).toHaveBeenCalled();
      const logged = warn.mock.calls.map((call) => call.map(String).join(" ")).join("\n");
      expect(logged).toContain("mode");
    } finally {
      warn.mockRestore();
    }
  });

  it("does not mark a stale-rev merge dirty after the retry landed", async () => {
    const server = new FakeServer();
    server.docs.set("theme", { rev: 1, doc: { mode: "dark", font: "mono" } });
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.refresh("theme");

    sync.save("theme", { mode: "light", font: "mono" });
    server.docs.set("theme", { rev: 5, doc: { mode: "dark", font: "mono" } });
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("theme")?.rev).toBe(6);
    const dirty = (sync as unknown as { dirty: Set<string> }).dirty;
    expect(dirty.has("theme")).toBe(false);
  });

  it("merges an existing server document on a first save", async () => {
    const server = new FakeServer();
    server.docs.set("theme", { rev: 3, doc: { mode: "dark", font: "mono" } });
    const sync = new SettingsSync(server, new MemoryStorage());

    sync.save("theme", { mode: "light" });
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("theme")).toEqual({
      rev: 4,
      doc: { mode: "light", font: "mono" },
    });
    expect(sync.cached("theme")?.doc).toEqual({ mode: "light", font: "mono" });
  });

  it("rebases a save that raced bootstrap onto the fetched revision", async () => {
    const server = new FakeServer();
    server.docs.set("layouts", { rev: 5, doc: { active: "server", extra: 1 } });
    const sync = new SettingsSync(server, new MemoryStorage());

    sync.save("layouts", { active: "local" });
    await sync.bootstrap([legacyLayouts]);
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("layouts")).toEqual({
      rev: 6,
      doc: { active: "local", extra: 1 },
    });
  });

  it("does not overwrite a newer save when an older flush lands", async () => {
    const server = new FakeServer();
    server.docs.set("theme", { rev: 1, doc: { a: 1, b: 1 } });
    const sync = new SettingsSync(server, new MemoryStorage());
    await sync.refresh("theme");

    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const originalPut = server.put.bind(server);
    let first = true;
    server.put = async (ns, doc, baseRev) => {
      if (first) {
        first = false;
        await gate;
      }
      return originalPut(ns, doc, baseRev);
    };

    sync.save("theme", { a: 2, b: 1 });
    await vi.advanceTimersByTimeAsync(300);
    // Another device writes while this device's first flush is in flight,
    // and this device makes a newer edit before that flush returns.
    server.docs.set("theme", { rev: 2, doc: { a: 1, b: 1, remote: 9 } });
    sync.save("theme", { a: 3, b: 1 });
    release();
    await vi.advanceTimersByTimeAsync(300);

    expect(server.docs.get("theme")).toEqual({
      rev: 4,
      doc: { a: 3, b: 1, remote: 9 },
    });
    expect(sync.cached("theme")?.doc).toEqual({ a: 3, b: 1, remote: 9 });
  });

  it("keys the cache by user id and clears it on sign-out", async () => {
    const storage = new MemoryStorage();
    const server = new FakeServer();
    const sync = new SettingsSync(server, storage);
    sync.setUser("1");
    await sync.bootstrap([legacyLayouts]);
    sync.save("layouts", { active: "user-one" });
    await vi.advanceTimersByTimeAsync(300);
    expect(sync.cached("layouts")?.doc).toEqual({ active: "user-one" });

    // Same device, another account: the first user's cached document must not
    // be read, while the first user's own cache survives on disk.
    const other = new SettingsSync(server, storage);
    other.setUser("2");
    expect(other.cached("layouts")).toBeUndefined();
    const returning = new SettingsSync(server, storage);
    returning.setUser("1");
    expect(returning.cached("layouts")?.doc).toEqual({ active: "user-one" });

    // Signing out removes the active user's cache from memory and storage.
    sync.clear();
    expect(sync.cached("layouts")).toBeUndefined();
    expect(storage.getItem("oc_settings_cache_v1:1")).toBeNull();
    expect(storage.getItem("oc_settings_base_v1:1")).toBeNull();
    expect(storage.getItem("oc_chart_layouts")).toBeNull();
    expect(storage.getItem("oc_settings_imported_v1")).toBeNull();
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

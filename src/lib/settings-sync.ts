import { safeStorage } from "./safe-storage.ts";

/**
 * Synced settings documents (docs/design/ACCOUNTS.md, ROADMAP 69.4/69.5).
 *
 * The server's `/api/settings` store is the account's copy; `localStorage`
 * is the offline cache. A document is read cache-first (a cold start offline
 * renders from the cache), refreshed from the server at startup, and written
 * back debounced with its `rev`. A `409 stale_rev` merges per top-level key
 * — the server's document under the local one, so keys this device changed
 * win and keys it never touched keep the other device's values — then retries
 * against the fresh rev.
 *
 * Legacy keys are imported exactly once: on the first bootstrap, a namespace
 * the server does not have yet takes the local value, and the resolved
 * document is written back to the legacy key, so existing readers keep
 * working synchronously.
 */

export interface SettingsEntry<T = unknown> {
  rev: number;
  doc: T;
}

/** The server answered a write with a newer revision (69.4's 409). */
export class StaleRevError extends Error {
  constructor(
    public rev: number,
    public doc: unknown,
  ) {
    super(`stale rev ${rev}`);
    this.name = "StaleRevError";
  }
}

export interface SettingsTransport {
  get(ns: string): Promise<SettingsEntry | null>;
  put(ns: string, doc: unknown, baseRev: number | null): Promise<number>;
}

/** The `/api/settings` store over fetch; the session cookie rides along. */
export function httpSettingsTransport(base = "/api"): SettingsTransport {
  const fetchJson = async (path: string, init?: RequestInit) => {
    const res = await fetch(`${base}${path}`, {
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      ...init,
    });
    const body = (await res.json().catch(() => null)) as Record<string, unknown> | null;
    return { res, body };
  };
  return {
    async get(ns) {
      const { res, body } = await fetchJson(`/settings/${encodeURIComponent(ns)}`);
      if (res.status === 404) return null;
      if (!res.ok) throw new Error(`settings get ${ns}: ${res.status}`);
      return { rev: Number(body?.rev ?? 0), doc: body?.doc };
    },
    async put(ns, doc, baseRev) {
      const { res, body } = await fetchJson(`/settings/${encodeURIComponent(ns)}`, {
        method: "PUT",
        body: JSON.stringify({ doc, baseRev }),
      });
      if (res.status === 409) {
        throw new StaleRevError(Number(body?.rev ?? 0), body?.doc);
      }
      if (!res.ok) throw new Error(`settings put ${ns}: ${res.status}`);
      return Number(body?.rev ?? 0);
    },
  };
}

export interface SyncStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

const CACHE_KEY = "oc_settings_cache_v1";
const BASE_KEY = "oc_settings_base_v1";
const IMPORTED_KEY = "oc_settings_imported_v1";
const SAVE_DEBOUNCE_MS = 250;

/** Anonymous/demo keeps the legacy key; a signed-in user gets one key each. */
function scopedKey(prefix: string, userId: string | null): string {
  return userId == null ? prefix : `${prefix}:${userId}`;
}

interface CacheFile {
  [ns: string]: SettingsEntry<unknown> | undefined;
}

type PlainDoc = Record<string, unknown>;
type Slot = unknown | typeof ABSENT;
const ABSENT = Symbol("absent");

interface PendingWrite {
  doc: unknown;
  baseRev: number;
  baseDoc: unknown;
  generation: number;
}

function plain(value: unknown): value is PlainDoc {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** One legacy localStorage key feeding one namespace, once. */
export interface LegacyNamespace {
  ns: string;
  /** Where the resolved document is written back for synchronous readers. */
  legacyKey: string;
  /** The local value to import when the server has none yet. */
  readLegacy: (storage: SyncStorage) => unknown;
  /** How the resolved document is written to the legacy key. */
  writeLegacy: (storage: SyncStorage, doc: unknown) => void;
}

/** JSON with object keys sorted, so two equal documents compare equal. */
function stable(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`;
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([key, nested]) => `${JSON.stringify(key)}:${stable(nested)}`);
    return `{${entries.join(",")}}`;
  }
  return JSON.stringify(value) ?? "null";
}

/**
 * Three-way per-key merge for the 409 path. `baseDoc` is the last document
 * this device synced: a key changed only on the server takes the server's
 * value (including a delete), a key changed only here takes the local value
 * (including a delete), and when both changed it local wins and the lost
 * server value is logged.
 */
export function mergeDocs(serverDoc: unknown, localDoc: unknown, baseDoc?: unknown): unknown {
  if (!plain(serverDoc) || !plain(localDoc)) return localDoc;
  const base: PlainDoc = plain(baseDoc) ? baseDoc : {};
  const keys = new Set([...Object.keys(base), ...Object.keys(serverDoc), ...Object.keys(localDoc)]);
  const read = (doc: PlainDoc, key: string): Slot =>
    Object.prototype.hasOwnProperty.call(doc, key) ? doc[key] : ABSENT;
  const same = (left: Slot, right: Slot): boolean =>
    left === ABSENT || right === ABSENT ? left === right : stable(left) === stable(right);
  const merged: PlainDoc = {};
  for (const key of keys) {
    const baseValue = read(base, key);
    const serverValue = read(serverDoc, key);
    const localValue = read(localDoc, key);
    let chosen: Slot;
    if (same(localValue, baseValue)) {
      chosen = serverValue;
    } else if (same(serverValue, baseValue) || same(localValue, serverValue)) {
      chosen = localValue;
    } else {
      console.warn(
        `[settings] merge conflict on key "${key}": local value kept, server value lost`,
        {
          local: localValue === ABSENT ? null : localValue,
          server: serverValue === ABSENT ? null : serverValue,
        },
      );
      chosen = localValue;
    }
    if (chosen !== ABSENT) merged[key] = chosen;
  }
  return merged;
}

export class SettingsSync {
  private cache: CacheFile = {};
  /** Namespace → the last document this device confirmed with the server. */
  private base = new Map<string, unknown>();
  private timers = new Map<string, ReturnType<typeof setTimeout>>();
  private pending = new Map<string, PendingWrite>();
  private generations = new Map<string, number>();
  private booted: Promise<void> | null = null;
  /** Off outside the OCD build: no store to sync to, and no 404 noise. */
  enabled = true;
  /** Namespace → its legacy key, filled by `bootstrap` (69.8 refreshes). */
  private legacy = new Map<string, LegacyNamespace>();
  /** Documents this device edited but could not send yet (offline). */
  private dirty = new Set<string>();
  private listeners = new Set<(ns: string) => void>();
  private userListeners = new Set<() => void>();
  private userId: string | null = null;
  /** Bumped whenever the active user or session changes; stale work is dropped. */
  private epoch = 0;

  constructor(
    private transport: SettingsTransport,
    private storage: SyncStorage = safeStorage,
  ) {
    this.loadCache();
  }

  setEnabled(enabled: boolean): void {
    this.enabled = enabled;
  }

  /** The user whose namespace cache the sync is currently bound to. */
  currentUser(): string | null {
    return this.userId;
  }

  /**
   * Bind the sync to the session's user (70.29): the namespace cache and the
   * merge base are stored under `key:<user id>`, so a second account on the
   * same device never reads the previous account's documents.
   */
  setUser(userId: string | number | null): void {
    const next = userId == null ? null : String(userId);
    if (next === this.userId) return;
    this.epoch += 1;
    this.resetRuntime();
    this.userId = next;
    this.cache = {};
    this.base.clear();
    this.loadCache();
    this.notifyUser();
  }

  /** Sign-out: drop the active user's cache and in-flight sync state. */
  clear(): void {
    const userId = this.userId;
    this.epoch += 1;
    this.resetRuntime();
    this.cache = {};
    this.base.clear();
    try {
      this.storage.removeItem(scopedKey(CACHE_KEY, userId));
      this.storage.removeItem(scopedKey(BASE_KEY, userId));
      if (userId != null) {
        // Purge the pre-user global cache too; its owner is unknown.
        this.storage.removeItem(CACHE_KEY);
        this.storage.removeItem(BASE_KEY);
      }
      for (const legacy of this.legacy.values()) {
        this.storage.removeItem(legacy.legacyKey);
      }
      this.storage.removeItem(IMPORTED_KEY);
    } catch {
      // Storage disabled: memory is cleared anyway.
    }
    this.legacy.clear();
    this.userId = null;
    this.notifyUser();
  }

  /** Fired when the bound user/session changes, so scoped readers reload. */
  onUserChange(listener: () => void): () => void {
    this.userListeners.add(listener);
    return () => this.userListeners.delete(listener);
  }

  private notifyUser(): void {
    for (const listener of [...this.userListeners]) {
      try {
        listener();
      } catch {
        // One stale reader must not stop the rest from switching user.
      }
    }
  }

  private resetRuntime(): void {
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.pending.clear();
    this.dirty.clear();
    this.generations.clear();
    this.booted = null;
  }

  private scoped(prefix: string): string {
    return scopedKey(prefix, this.userId);
  }

  private loadCache(): void {
    try {
      const raw = this.storage.getItem(this.scoped(CACHE_KEY));
      this.cache = raw ? (JSON.parse(raw) as CacheFile) : {};
    } catch {
      this.cache = {};
    }
    try {
      const raw = this.storage.getItem(this.scoped(BASE_KEY));
      const stored = raw ? (JSON.parse(raw) as Record<string, unknown>) : {};
      this.base = new Map(Object.entries(stored));
    } catch {
      this.base = new Map();
    }
  }

  private persistCache(): void {
    try {
      this.storage.setItem(this.scoped(CACHE_KEY), JSON.stringify(this.cache));
    } catch {
      // A full store must not break the app; the server copy still exists.
    }
  }

  private persistBase(): void {
    try {
      this.storage.setItem(this.scoped(BASE_KEY), JSON.stringify(Object.fromEntries(this.base)));
    } catch {
      // A full store must not break the app; the server copy still exists.
    }
  }

  /** Notified after `refresh` fetched a newer document (69.8). */
  onSettingsChange(listener: (ns: string) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /**
   * A `settings.changed {ns, rev}` arrived: fetch that document and hand it to
   * this device's readers. A write still queued here is left alone — it lands
   * on its own and the event that follows carries the merged rev.
   */
  async refresh(ns: string): Promise<void> {
    if (!this.enabled || this.timers.has(ns) || this.pending.has(ns)) return;
    const epoch = this.epoch;
    let server: SettingsEntry | null;
    try {
      server = await this.transport.get(ns);
    } catch {
      return; // Offline: the cache stands.
    }
    if (epoch !== this.epoch) return;
    // A local save started while the GET was in flight; leave its optimistic
    // document alone and let its flush land.
    if (this.timers.has(ns) || this.pending.has(ns)) return;
    const cached = this.cache[ns];
    if (server && cached && cached.rev >= server.rev && !this.dirty.has(ns)) return;
    const legacy = this.legacy.get(ns);
    // A 404 on a namespace this device knew is the other device's delete: the
    // tombstone is the newer state, so the cache and the legacy key go.
    if (!server) {
      if (!cached) return;
      delete this.cache[ns];
      this.base.delete(ns);
      this.dirty.delete(ns);
      this.persistCache();
      this.persistBase();
      if (legacy) legacy.writeLegacy(this.storage, null);
      this.notify(ns);
      return;
    }
    // An edit this device never landed is not overwritten: merge it under the
    // server's document (local keys win) and push the result.
    if (this.dirty.has(ns) && cached) {
      const merged = mergeDocs(server.doc, cached.doc, this.base.get(ns));
      if (JSON.stringify(merged) !== JSON.stringify(server.doc)) {
        try {
          const rev = await this.transport.put(ns, merged, server.rev);
          if (epoch !== this.epoch) return;
          this.base.set(ns, merged);
          if (this.timers.has(ns) || this.pending.has(ns)) {
            // A newer local edit arrived during the merge: advance the rev
            // but keep its optimistic document and its pending flush.
            const fresh = this.cache[ns];
            this.cache[ns] = { rev, doc: fresh?.doc ?? merged };
            this.persistCache();
            this.persistBase();
            return;
          }
          this.cache[ns] = { rev, doc: merged };
          this.dirty.delete(ns);
          this.persistCache();
          this.persistBase();
          if (legacy) legacy.writeLegacy(this.storage, merged);
          this.notify(ns);
          return;
        } catch {
          return; // Still offline; the next change retries.
        }
      }
      this.dirty.delete(ns);
    }
    this.cache[ns] = server;
    this.base.set(ns, server.doc);
    this.persistCache();
    this.persistBase();
    if (legacy) legacy.writeLegacy(this.storage, server.doc);
    this.notify(ns);
  }

  private notify(ns: string): void {
    for (const listener of [...this.listeners]) {
      try {
        listener(ns);
      } catch {
        // A broken subscriber must not swallow the refresh.
      }
    }
  }

  /** The cached document and rev, if this device has seen the namespace. */
  cached<T = unknown>(ns: string): SettingsEntry<T> | undefined {
    return this.cache[ns] as SettingsEntry<T> | undefined;
  }

  /**
   * One-time startup pass: import legacy values the server lacks, then
   * refresh every known namespace from the server. Offline, the cache (and
   * the legacy keys it feeds) stands. Running twice is a no-op.
   */
  bootstrap(legacy: LegacyNamespace[]): Promise<void> {
    // Registered before the first await, so a `settings.changed` that lands
    // while bootstrap is still fetching still writes the legacy key.
    for (const item of legacy) this.legacy.set(item.ns, item);
    if (!this.enabled) return Promise.resolve();
    this.booted ??= this.runBootstrap(legacy);
    return this.booted;
  }

  private async runBootstrap(legacy: LegacyNamespace[]): Promise<void> {
    const epoch = this.epoch;
    const imported = this.storage.getItem(IMPORTED_KEY) === "1";
    // The import flag is earned per namespace: set only when every one
    // resolved (server answered, or its import landed). A dead network on
    // first run must not burn the one-time import.
    let allResolved = true;
    for (const item of legacy) {
      let server: SettingsEntry | null;
      try {
        server = await this.transport.get(item.ns);
      } catch {
        if (epoch !== this.epoch) return;
        allResolved = false;
        const cached = this.cache[item.ns];
        if (cached) item.writeLegacy(this.storage, cached.doc);
        continue;
      }
      if (epoch !== this.epoch) return;
      const cached = this.cache[item.ns];
      if (server) {
        const unsent =
          cached !== undefined &&
          cached.rev === server.rev &&
          JSON.stringify(cached.doc) !== JSON.stringify(server.doc);
        if (unsent) {
          // An edit this device made at the server's rev but never landed
          // (it was offline): push it now instead of overwriting it.
          try {
            const rev = await this.transport.put(item.ns, cached.doc, server.rev);
            if (epoch !== this.epoch) return;
            this.cache[item.ns] = { rev, doc: cached.doc };
            this.base.set(item.ns, cached.doc);
          } catch {
            if (epoch !== this.epoch) return;
            this.cache[item.ns] = server;
            this.base.set(item.ns, server.doc);
          }
        } else if (!cached || server.rev >= cached.rev) {
          this.cache[item.ns] = server;
          this.base.set(item.ns, server.doc);
        }
        item.writeLegacy(this.storage, this.cache[item.ns]?.doc);
        continue;
      }
      if (!imported) {
        const local = item.readLegacy(this.storage);
        if (local !== undefined) {
          try {
            const rev = await this.transport.put(item.ns, local, null);
            if (epoch !== this.epoch) return;
            this.cache[item.ns] = { rev, doc: local };
            this.base.set(item.ns, local);
            continue;
          } catch {
            if (epoch !== this.epoch) return;
            // Offline or refused: import retries next start.
            allResolved = false;
            continue;
          }
        }
      }
      if (cached) item.writeLegacy(this.storage, cached.doc);
    }
    if (epoch !== this.epoch) return;
    if (!imported && allResolved) {
      try {
        this.storage.setItem(IMPORTED_KEY, "1");
      } catch {
        // Import retries next start; the server-side check above keeps it
        // from overwriting anything already synced.
      }
    }
    this.persistCache();
    this.persistBase();
    for (const item of legacy) this.notify(item.ns);
  }

  /** Queue a document write, coalesced per namespace. */
  save(ns: string, doc: unknown): void {
    if (!this.enabled) return;
    // A document this device applied from the server is not written back:
    // every echo PUT would bump the rev and wake every other device again.
    const fresh = this.cache[ns];
    if (fresh && fresh.rev > 0 && stable(fresh.doc) === stable(doc)) return;
    // Keep the document we last synced before the optimistic overwrite; the
    // 409 merge needs it to tell a local change from an untouched stale key.
    if (fresh && fresh.rev > 0 && !this.base.has(ns)) {
      this.base.set(ns, fresh.doc);
      this.persistBase();
    }
    // Optimistic cache first: a reload before the PUT lands renders this
    // edit, never the older cached copy over the legacy key.
    const generation = (this.generations.get(ns) ?? 0) + 1;
    this.generations.set(ns, generation);
    const baseRev = fresh?.rev ?? 0;
    const baseDoc = this.base.get(ns) ?? (fresh && fresh.rev > 0 ? fresh.doc : undefined);
    this.pending.set(ns, { doc, baseRev, baseDoc, generation });
    this.cache[ns] = { rev: baseRev, doc };
    this.persistCache();
    const timer = this.timers.get(ns);
    if (timer) clearTimeout(timer);
    this.timers.set(
      ns,
      setTimeout(() => {
        this.timers.delete(ns);
        void this.flush(ns);
      }, SAVE_DEBOUNCE_MS),
    );
  }

  private landed(ns: string, generation: number, rev: number, doc: unknown): void {
    // The server now holds `doc`: it is the base for the next merge even when
    // a newer local edit is already waiting.
    this.base.set(ns, doc);
    if (this.generations.get(ns) === generation) {
      this.cache[ns] = { rev, doc };
      this.pending.delete(ns);
      this.dirty.delete(ns);
    } else {
      const fresh = this.cache[ns];
      this.cache[ns] = { rev: Math.max(rev, fresh?.rev ?? rev), doc: fresh?.doc ?? doc };
    }
    this.persistCache();
    this.persistBase();
  }

  private async flush(ns: string): Promise<void> {
    const pending = this.pending.get(ns);
    if (!pending) return;
    const epoch = this.epoch;
    const { generation } = pending;
    let doc = pending.doc;
    let baseRev = pending.baseRev;
    let mergeBase = pending.baseDoc;
    const cached = this.cache[ns];
    if (cached && cached.rev !== baseRev) {
      // Bootstrap, a refresh or an older flush advanced the server state
      // while this save was queued: rebase instead of writing the snapshot
      // against the newer rev.
      const serverDoc = this.base.get(ns) ?? cached.doc;
      doc = mergeDocs(serverDoc, doc, pending.baseDoc);
      baseRev = cached.rev;
      mergeBase = serverDoc;
    }
    try {
      if (baseRev === 0) {
        // Never synced: read before the first write so an existing server
        // document is merged, not overwritten with a null base.
        const server = await this.transport.get(ns);
        if (epoch !== this.epoch) return;
        if (server) {
          doc = mergeDocs(server.doc, doc, pending.baseDoc);
          baseRev = server.rev;
          mergeBase = server.doc;
        }
      }
      const rev = await this.transport.put(ns, doc, baseRev === 0 ? null : baseRev);
      if (epoch !== this.epoch) return;
      this.landed(ns, generation, rev, doc);
      return;
    } catch (error) {
      if (error instanceof StaleRevError) {
        const merged = mergeDocs(error.doc, doc, mergeBase);
        try {
          const rev = await this.transport.put(ns, merged, error.rev === 0 ? null : error.rev);
          if (epoch !== this.epoch) return;
          this.landed(ns, generation, rev, merged);
          return;
        } catch {
          if (epoch !== this.epoch) return;
          // Still refused (or offline): keep the merged local document and
          // the rev we now know; the next change retries from there.
          if (this.generations.get(ns) === generation) {
            this.cache[ns] = { rev: error.rev, doc: merged };
            this.pending.delete(ns);
          }
        }
      } else if (this.generations.get(ns) === generation) {
        if (epoch !== this.epoch) return;
        this.pending.delete(ns);
      }
      if (epoch !== this.epoch) return;
      // Any other failure (offline) keeps the local cache; the value stays
      // in the caller's own store and the next change retries.
      this.dirty.add(ns);
      this.persistCache();
      this.persistBase();
    }
  }
}

/** The one sync instance the terminal writes through. */
export const settingsSync = new SettingsSync(httpSettingsTransport());

const jsonLegacy = (key: string) => ({
  readLegacy: (storage: SyncStorage) => {
    const raw = storage.getItem(key);
    if (!raw) return undefined;
    try {
      return JSON.parse(raw) as unknown;
    } catch {
      return undefined;
    }
  },
  writeLegacy: (storage: SyncStorage, doc: unknown) => {
    try {
      storage.setItem(key, JSON.stringify(doc));
    } catch {
      // A full store must not break the app.
    }
  },
});

/**
 * The namespaces the terminal syncs (69.5), with the legacy keys each one
 * replaces. Layouts and hotkeys have real legacy values to import; panels
 * are new (their state was never persisted), so only the server copy and
 * the cache key below carry them.
 */
export const SETTINGS_BOOTSTRAP: LegacyNamespace[] = [
  { ns: "layouts", legacyKey: "oc_chart_layouts", ...jsonLegacy("oc_chart_layouts") },
  {
    ns: "hotkeys",
    legacyKey: "oc_commands_keymap",
    readLegacy: (storage) => {
      const keymap = storage.getItem("oc_commands_keymap");
      const profiles = storage.getItem("oc_commands_profiles");
      if (!keymap && !profiles) return undefined;
      const parse = (raw: string | null) => {
        try {
          return raw ? JSON.parse(raw) : {};
        } catch {
          return {};
        }
      };
      return { keymap: parse(keymap), profiles: parse(profiles) };
    },
    writeLegacy: (storage, doc) => {
      const value = doc as { keymap?: unknown; profiles?: unknown } | null;
      if (!value || typeof value !== "object") return;
      try {
        if (value.keymap !== undefined) {
          storage.setItem("oc_commands_keymap", JSON.stringify(value.keymap));
        }
        if (value.profiles !== undefined) {
          storage.setItem("oc_commands_profiles", JSON.stringify(value.profiles));
        }
      } catch {
        // A full store must not break the app.
      }
    },
  },
  { ns: "panels", legacyKey: "oc_terminal_panels", ...jsonLegacy("oc_terminal_panels") },
  {
    ns: "indicatorTemplates",
    legacyKey: "oc_indicator_templates",
    readLegacy: (storage) => {
      const user = settingsSync.currentUser();
      const key = user == null ? "oc_indicator_templates" : `oc_indicator_templates:${user}`;
      const raw = storage.getItem(key);
      if (!raw) return undefined;
      try {
        return JSON.parse(raw) as unknown;
      } catch {
        return undefined;
      }
    },
    writeLegacy: (storage, doc) => {
      const user = settingsSync.currentUser();
      const key = user == null ? "oc_indicator_templates" : `oc_indicator_templates:${user}`;
      try {
        if (doc == null) storage.removeItem(key);
        else storage.setItem(key, JSON.stringify(doc));
      } catch {
        // A full store must not break the app.
      }
    },
  },
];

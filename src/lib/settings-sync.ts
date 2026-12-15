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
const IMPORTED_KEY = "oc_settings_imported_v1";
const SAVE_DEBOUNCE_MS = 250;

interface CacheFile {
  [ns: string]: SettingsEntry<unknown> | undefined;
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

/** Shallow per-key merge for the 409 path: local keys win, the rest is the server's. */
export function mergeDocs(serverDoc: unknown, localDoc: unknown): unknown {
  const plain = (value: unknown): value is Record<string, unknown> =>
    typeof value === "object" && value !== null && !Array.isArray(value);
  if (plain(serverDoc) && plain(localDoc)) {
    return { ...serverDoc, ...localDoc };
  }
  return localDoc;
}

export class SettingsSync {
  private cache: CacheFile = {};
  private timers = new Map<string, ReturnType<typeof setTimeout>>();
  private booted: Promise<void> | null = null;
  /** Off outside the OCD build: no store to sync to, and no 404 noise. */
  enabled = true;

  constructor(
    private transport: SettingsTransport,
    private storage: SyncStorage = safeStorage,
  ) {
    this.loadCache();
  }

  setEnabled(enabled: boolean): void {
    this.enabled = enabled;
  }

  private loadCache(): void {
    try {
      const raw = this.storage.getItem(CACHE_KEY);
      this.cache = raw ? (JSON.parse(raw) as CacheFile) : {};
    } catch {
      this.cache = {};
    }
  }

  private persistCache(): void {
    try {
      this.storage.setItem(CACHE_KEY, JSON.stringify(this.cache));
    } catch {
      // A full store must not break the app; the server copy still exists.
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
    if (!this.enabled) return Promise.resolve();
    this.booted ??= this.runBootstrap(legacy);
    return this.booted;
  }

  private async runBootstrap(legacy: LegacyNamespace[]): Promise<void> {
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
        allResolved = false;
        const cached = this.cache[item.ns];
        if (cached) item.writeLegacy(this.storage, cached.doc);
        continue;
      }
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
            this.cache[item.ns] = { rev, doc: cached.doc };
          } catch {
            this.cache[item.ns] = server;
          }
        } else if (!cached || server.rev >= cached.rev) {
          this.cache[item.ns] = server;
        }
        item.writeLegacy(this.storage, this.cache[item.ns]?.doc);
        continue;
      }
      if (!imported) {
        const local = item.readLegacy(this.storage);
        if (local !== undefined) {
          try {
            const rev = await this.transport.put(item.ns, local, null);
            this.cache[item.ns] = { rev, doc: local };
            continue;
          } catch {
            // Offline or refused: import retries next start.
            allResolved = false;
            continue;
          }
        }
      }
      if (cached) item.writeLegacy(this.storage, cached.doc);
    }
    if (!imported && allResolved) {
      try {
        this.storage.setItem(IMPORTED_KEY, "1");
      } catch {
        // Import retries next start; the server-side check above keeps it
        // from overwriting anything already synced.
      }
    }
    this.persistCache();
  }

  /** Queue a document write, coalesced per namespace. */
  save(ns: string, doc: unknown): void {
    if (!this.enabled) return;
    // Optimistic cache first: a reload before the PUT lands renders this
    // edit, never the older cached copy over the legacy key.
    this.cache[ns] = { rev: this.cache[ns]?.rev ?? 0, doc };
    this.persistCache();
    const pending = this.timers.get(ns);
    if (pending) clearTimeout(pending);
    this.timers.set(
      ns,
      setTimeout(() => {
        this.timers.delete(ns);
        void this.flush(ns, doc);
      }, SAVE_DEBOUNCE_MS),
    );
  }

  private async flush(ns: string, doc: unknown): Promise<void> {
    // Rev 0 is the optimistic placeholder for "never synced": write without
    // a base instead of provoking a conflict nobody can win.
    const cachedRev = this.cache[ns]?.rev ?? 0;
    const baseRev = cachedRev === 0 ? null : cachedRev;
    try {
      const rev = await this.transport.put(ns, doc, baseRev);
      this.cache[ns] = { rev, doc };
    } catch (error) {
      if (error instanceof StaleRevError) {
        const merged = mergeDocs(error.doc, doc);
        try {
          const rev = await this.transport.put(ns, merged, error.rev === 0 ? null : error.rev);
          this.cache[ns] = { rev, doc: merged };
        } catch {
          // Still refused (or offline): keep the cache as it was; the next
          // save retries against the rev we now know.
          this.cache[ns] = { rev: error.rev, doc: error.doc };
        }
      }
      // Any other failure (offline) keeps the previous cache; the value
      // stays in the caller's own store and the next change retries.
      this.persistCache();
      return;
    }
    this.persistCache();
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
];

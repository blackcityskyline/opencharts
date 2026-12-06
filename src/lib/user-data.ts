import { getAdapter, hasAdapter } from "../adapter/registry.ts";
import type { StorageDriver } from "../adapter/types.ts";
import { safeStorage } from "./safe-storage.ts";

/**
 * Per-user keys (`oc_indicators`, chart preferences, favourites, templates…)
 * go through this instead of `safeStorage` directly.
 *
 * When the installed adapter keeps storage, writes reach it; reads prefer its
 * answer. The device cache is still written on every set, so the terminal
 * opens offline and a synchronous read never has to wait for the network. An
 * async driver (the ocd server) is hydrated into that cache in the background;
 * live refresh of an open chart is a separate concern.
 *
 * The full key list lives in docs/BACKEND.md ("Keys kept outside storage").
 */

/** Fired after any per-user write, so live subscribers (symbol interest) react. */
export const USER_DATA_CHANGED = "oc:user-data";

function driver(): StorageDriver | undefined {
  // Only an ocd build talks to the server. Everywhere else the keys are the
  // device's own raw `oc_*` values (pre-18.5 behaviour), even when the
  // installed adapter keeps account-scoped storage (Hyperliquid does). Routing
  // through it made favourites, indicators and intervals vanish on upgrade.
  if (import.meta.env.VITE_OCD !== "1") return undefined;
  return hasAdapter() ? getAdapter().storage : undefined;
}

export const userData = {
  get(key: string): string | null {
    const cached = safeStorage.getItem(key);
    const storage = driver();
    if (!storage) return cached;
    try {
      const value = storage.get(key);
      if (value === null || typeof value === "string") return value;
      // Async driver: serve the cache now and fill it for the next load.
      if (cached == null) {
        void Promise.resolve(value)
          .then((remote) => {
            if (remote != null) safeStorage.setItem(key, remote);
          })
          .catch(() => {});
      }
    } catch {
      // A broken driver must not take the preference down with it.
    }
    return cached;
  },

  set(key: string, value: string): void {
    safeStorage.setItem(key, value);
    // Live subscribers (the chart's symbol interest) react without a re-render.
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent(USER_DATA_CHANGED, { detail: key }));
    }
    forward(() => driver()?.set(key, value));
  },

  /**
   * Fetch the authoritative value from the adapter and update the cache.
   * Used by the kv-event bridge, so `get` can stay synchronous.
   */
  async refresh(key: string): Promise<string | null> {
    const storage = driver();
    if (!storage) return safeStorage.getItem(key);
    try {
      const value = await storage.get(key);
      if (value == null) safeStorage.removeItem(key);
      else safeStorage.setItem(key, value);
      return value;
    } catch {
      return safeStorage.getItem(key);
    }
  },

  remove(key: string): void {
    safeStorage.removeItem(key);
    forward(() => driver()?.remove(key));
  },

  /** Parse a JSON value, falling back when it is missing or corrupt. */
  getJSON<T>(key: string, fallback: T): T {
    const raw = userData.get(key);
    if (raw == null) return fallback;
    try {
      const parsed: unknown = JSON.parse(raw);
      return (parsed ?? fallback) as T;
    } catch {
      return fallback;
    }
  },

  setJSON(key: string, value: unknown): void {
    try {
      userData.set(key, JSON.stringify(value));
    } catch {
      // Circular structures throw inside stringify.
    }
  },
};

function forward(run: () => void | Promise<void>): void {
  try {
    void Promise.resolve(run()).catch(() => {});
  } catch {
    // The synchronous driver may throw; the cache already has the value.
  }
}

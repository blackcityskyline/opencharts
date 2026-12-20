import type { StorageDriver } from "../../src/adapter/types.ts";
import { safeStorage } from "../../src/lib/safe-storage.ts";

/**
 * `StorageDriver` backed by `ocd`'s key-value API (docs/BACKEND.md → Key-value).
 *
 * The browser keeps a write-through cache, so drawings and templates still
 * open without the server. Every write carries the last `rev` it saw; on 409
 * the driver merges the server's list with the local one by drawing `id` and
 * retries. Writes that cannot reach the server go to a small retry queue that
 * is flushed before the next operation.
 *
 * ```ts
 * const storage = createOcdStorage("");        // same origin, behind nginx
 * const storage = createOcdStorage("https://box:3443");
 * ```
 */

interface KvRecord {
  key: string;
  value: string;
  rev: number;
  updatedAt: number;
}

interface ConflictBody {
  error?: { code: string; message: string };
  current: KvRecord | null;
}

interface PutReply {
  rev: number;
}

type QueuedSet = { op: "set"; key: string; value: string };
type QueuedRemove = { op: "remove"; key: string };
type Queued = QueuedSet | QueuedRemove;

const DRAWING_PREFIX = "oc_drawings_";
const CACHE = "ocd.cache:";
const REV = "ocd.rev:";
const QUEUE = "ocd.queue";
const DELETED = "ocd.deleted:";

/**
 * A 404 is an answer too. Missing keys used to be re-fetched on every read —
 * 377 GETs in 60 s for a `trader_prefs` that did not exist (28.6) — so a miss
 * is remembered for a minute. A kv event or a write clears it: the key may
 * exist by then. Module-level because every driver in the tab (the adapter and
 * the live-sync socket) must agree.
 */
const MISSING_TTL_MS = 60_000;
const missingUntil = new Map<string, number>();

/**
 * Bumped when the signed-in user changes or signs out. Storage instances from
 * the previous session must not write their cached/queued values back after
 * the cache was cleared (70.11).
 */
let storageEpoch = 0;

export function resetOcdStorageState(): void {
  storageEpoch += 1;
  missingUntil.clear();
}

/**
 * Writes for one key run one after another.
 *
 * Two writers can be in flight at once (the mount upload and the click, a
 * template and a settings change). Without this order, the older payload's
 * 409-retry lands *after* the newer write with a freshly read revision and
 * replaces it — the added indicator disappeared about 400 ms after the click.
 */
const writeChains = new Map<string, Promise<void>>();

function serialized<T>(key: string, run: () => Promise<T>): Promise<T> {
  const previous = writeChains.get(key) ?? Promise.resolve();
  const next = previous.then(run, run);
  writeChains.set(
    key,
    next.then(
      () => undefined,
      () => undefined,
    ),
  );
  return next;
}

/** The key may exist now (a `kv` event or a local write): fetch it next time. */
export function forgetMissing(key: string): void {
  missingUntil.delete(key);
}

function isMissing(key: string): boolean {
  const expires = missingUntil.get(key);
  if (expires == null) return false;
  if (expires > Date.now()) return true;
  missingUntil.delete(key);
  return false;
}

const cacheKey = (key: string) => `${CACHE}${key}`;
const revKey = (key: string) => `${REV}${key}`;
const deletedKey = (key: string) => `${DELETED}${key}`;

function readRev(key: string): number | undefined {
  const raw = safeStorage.getItem(revKey(key));
  if (raw == null) return undefined;
  const rev = Number(raw);
  return Number.isFinite(rev) ? rev : undefined;
}

/**
 * Cache write, ordered by revision.
 *
 * A GET issued before a PUT can answer after it. Writing that answer as-is puts
 * the previous list in front of the terminal, whose kv listener then reloads it
 * and the indicator just added disappears. A response older than the revision
 * already cached is dropped; the same revision still overwrites (idempotent),
 * so reconnects behave as before.
 */
function writeCache(key: string, value: string, rev?: number): boolean {
  const known = readRev(key);
  if (rev != null && known != null && rev < known) return false;
  safeStorage.setItem(cacheKey(key), value);
  if (rev != null) safeStorage.setItem(revKey(key), String(rev));
  return true;
}

function forget(key: string): void {
  safeStorage.removeItem(cacheKey(key));
  safeStorage.removeItem(revKey(key));
  safeStorage.removeItem(deletedKey(key));
}

function rowIds(value: string | null): string[] | null {
  if (value == null) return null;
  try {
    const parsed: unknown = JSON.parse(value);
    return Array.isArray(parsed) && parsed.every(isRow)
      ? parsed.map((row) => rowId(row) as string)
      : null;
  } catch {
    return null;
  }
}

function readDeleted(key: string): string[] {
  const parsed = safeStorage.getJSON<string[]>(deletedKey(key), []);
  return Array.isArray(parsed) ? parsed : [];
}

/** Remember ids present before a local write but missing after it. */
function rememberDeleted(key: string, previous: string | null, next: string): void {
  const before = rowIds(previous);
  const after = rowIds(next);
  if (!before || !after) return;
  const kept = new Set(after);
  const removed = before.filter((id) => !kept.has(id));
  if (removed.length === 0) return;
  const all = new Set([...readDeleted(key), ...removed]);
  safeStorage.setItem(deletedKey(key), JSON.stringify([...all]));
}

function readQueue(): Queued[] {
  const parsed = safeStorage.getJSON<Queued[]>(QUEUE, []);
  return Array.isArray(parsed) ? parsed : [];
}

function writeQueue(queue: Queued[]): void {
  safeStorage.setItem(QUEUE, JSON.stringify(queue));
}

function enqueue(entry: Queued): void {
  const queue = readQueue().filter((item) => item.key !== entry.key);
  queue.push(entry);
  writeQueue(queue);
}

/** Drop every queued write for a key; a new local write supersedes them. */
function dropQueued(key: string): void {
  writeQueue(readQueue().filter((item) => item.key !== key));
}

/** Drop one entry that has just been delivered. */
function dropQueuedEntry(entry: Queued): void {
  const delivered = JSON.stringify(entry);
  writeQueue(readQueue().filter((item) => JSON.stringify(item) !== delivered));
}

/**
 * Local change wins per id; deletions this device made are not resurrected by
 * the server row the conflict reported. Values that are not id lists fall back
 * to the local one.
 */
export function mergeValues(
  serverValue: string,
  localValue: string,
  deleted: string[] = [],
): string {
  try {
    const server: unknown = JSON.parse(serverValue);
    const local: unknown = JSON.parse(localValue);
    if (
      Array.isArray(server) &&
      Array.isArray(local) &&
      server.every(isRow) &&
      local.every(isRow)
    ) {
      const dropped = new Set(deleted);
      const byId = new Map<string, { id?: string; uid?: string }>();
      for (const row of server) {
        const id = rowId(row) as string;
        if (!dropped.has(id)) byId.set(id, row);
      }
      for (const row of local) byId.set(rowId(row) as string, row);
      return JSON.stringify([...byId.values()]);
    }
  } catch {
    // Not JSON, or not a list: the local value is the user's latest intent.
  }
  return localValue;
}

/**
 * A write from a device with no known rev: the server value wins, except that
 * drawings the server does not have are added (by id). `null` means "nothing
 * to send".
 */
export function mergeForNewDevice(
  key: string,
  serverValue: string,
  localValue: string,
): string | null {
  if (!key.startsWith(DRAWING_PREFIX)) return null;
  try {
    const server: unknown = JSON.parse(serverValue);
    const local: unknown = JSON.parse(localValue);
    if (
      !Array.isArray(server) ||
      !Array.isArray(local) ||
      !server.every(isRow) ||
      !local.every(isRow)
    ) {
      return null;
    }
    const ids = new Set(server.map((row) => rowId(row)));
    const added = local.filter((row) => !ids.has(rowId(row)));
    return added.length === 0 ? null : JSON.stringify([...server, ...added]);
  } catch {
    return null;
  }
}

function isRow(value: unknown): value is { id?: string; uid?: string } {
  return typeof value === "object" && value !== null && rowId(value) != null;
}

/** Drawings are keyed `id`, the stored indicator list by its `uid`. */
function rowId(value: unknown): string | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const row = value as { id?: unknown; uid?: unknown };
  if (typeof row.id === "string") return row.id;
  if (typeof row.uid === "string") return row.uid;
  return undefined;
}

export function createOcdStorage(baseUrl = ""): StorageDriver {
  const url = (key: string) => `${baseUrl}/api/kv/${encodeURIComponent(key)}`;
  const epoch = storageEpoch;
  const current = () => epoch === storageEpoch;

  async function putOnce(
    key: string,
    value: string,
    baseRev: number | undefined,
  ): Promise<PutReply | "conflict" | Error> {
    try {
      const response = await fetch(url(key), {
        method: "PUT",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(baseRev == null ? { value } : { value, baseRev }),
      });
      if (response.status === 409) {
        const body = (await response.json()) as ConflictBody;
        if (!current()) return new Error("ocd: session changed");
        if (body.current) {
          writeCache(key, body.current.value, body.current.rev);
        } else {
          // Deleted server-side: the next attempt must create, not PUT a
          // stale rev forever (23.7).
          safeStorage.removeItem(revKey(key));
        }
        return "conflict";
      }
      if (!response.ok) return new Error(`ocd: PUT ${key} → ${response.status}`);
      const body = (await response.json()) as PutReply;
      if (!current()) return new Error("ocd: session changed");
      return body;
    } catch (error) {
      return error instanceof Error ? error : new Error(String(error));
    }
  }

  /** The server's copy, `null` when absent, or the network error. */
  async function loadRemote(key: string): Promise<KvRecord | null | Error> {
    try {
      const response = await fetch(url(key), { credentials: "include" });
      if (response.status === 404) return null;
      if (!response.ok) return new Error(`ocd: GET ${key} → ${response.status}`);
      const record = (await response.json()) as KvRecord;
      if (!current()) return new Error("ocd: session changed");
      writeCache(key, record.value, record.rev);
      return record;
    } catch (error) {
      return error instanceof Error ? error : new Error(String(error));
    }
  }

  async function syncSet(key: string, value: string): Promise<boolean> {
    let payload = value;
    let rev = readRev(key);

    // A device that has never read this key must not write blindly: ask first,
    // and let the server win. Drawings only add ids the server lacks (23.6).
    if (rev === undefined) {
      const remote = await loadRemote(key);
      if (remote instanceof Error) return false;
      if (remote) {
        rev = remote.rev;
        const merged = mergeForNewDevice(key, remote.value, value);
        if (merged === null) return true;
        payload = merged;
      }
    }

    // Two merges are enough for the single-user case; more would mean writers
    // are racing in a tight loop and the queue is the safer place.
    for (let attempt = 0; attempt < 3; attempt += 1) {
      const result = await putOnce(key, payload, rev);
      if (result === "conflict") {
        const current = safeStorage.getItem(cacheKey(key));
        payload = mergeValues(current ?? "null", payload, readDeleted(key));
        rev = readRev(key);
        continue;
      }
      if (result instanceof Error) return false;
      if (!current()) return false;
      writeCache(key, payload, result.rev);
      safeStorage.removeItem(deletedKey(key));
      return true;
    }
    return false;
  }

  async function syncRemove(key: string, baseRev?: number): Promise<boolean> {
    // Two attempts: a 409 means another device wrote after this device's read,
    // and an explicit delete still wins on the revision the server reports.
    for (let attempt = 0; attempt < 2; attempt += 1) {
      try {
        const response = await fetch(url(key), {
          method: "DELETE",
          credentials: "include",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(baseRev == null ? {} : { baseRev }),
        });
        if (response.status === 409) {
          const body = (await response.json()) as ConflictBody;
          if (!body.current) return true;
          baseRev = body.current.rev;
          continue;
        }
        return current() && (response.ok || response.status === 404);
      } catch {
        return false;
      }
    }
    return false;
  }

  async function flush(): Promise<void> {
    if (!current()) return;
    // Failed entries stay queued; delivered ones remove themselves, so the
    // snapshot is never written back over a newer entry (24.1).
    for (const entry of readQueue()) {
      if (!current()) return;
      const done = await serialized(entry.key, () =>
        entry.op === "set" ? syncSet(entry.key, entry.value) : syncRemove(entry.key),
      );
      if (done) dropQueuedEntry(entry);
    }
  }

  return {
    async get(key) {
      if (!current()) return null;
      if (isMissing(key)) return null;
      await flush();
      try {
        const response = await fetch(url(key), { credentials: "include" });
        if (!current()) return null;
        if (response.status === 404) {
          forget(key);
          missingUntil.set(key, Date.now() + MISSING_TTL_MS);
          return null;
        }
        if (!response.ok) throw new Error(`ocd: GET ${key} → ${response.status}`);
        const record = (await response.json()) as KvRecord;
        if (!current()) return null;
        const fresh = writeCache(key, record.value, record.rev);
        missingUntil.delete(key);
        // A stale answer must not step back over a newer local write.
        return fresh ? record.value : (safeStorage.getItem(cacheKey(key)) ?? record.value);
      } catch {
        return current() ? safeStorage.getItem(cacheKey(key)) : null;
      }
    },

    async set(key, value) {
      if (!current()) return;
      forgetMissing(key);
      // The new value is newer than anything queued for this key: drop it
      // before the network attempt, or a later flush would send it anyway.
      dropQueued(key);
      // Write-through first: a closed tab must not lose the drawing.
      rememberDeleted(key, safeStorage.getItem(cacheKey(key)), value);
      writeCache(key, value);
      await serialized(key, async () => {
        if (!(await syncSet(key, value)) && current()) {
          enqueue({ op: "set", key, value });
        }
      });
    },

    async remove(key) {
      if (!current()) return;
      forgetMissing(key);
      const baseRev = readRev(key);
      dropQueued(key);
      forget(key);
      await serialized(key, async () => {
        if (!(await syncRemove(key, baseRev)) && current()) {
          enqueue({ op: "remove", key });
        }
      });
    },
  };
}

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

const CACHE = "ocd.cache:";
const REV = "ocd.rev:";
const QUEUE = "ocd.queue";

const cacheKey = (key: string) => `${CACHE}${key}`;
const revKey = (key: string) => `${REV}${key}`;

function readRev(key: string): number | undefined {
  const raw = safeStorage.getItem(revKey(key));
  if (raw == null) return undefined;
  const rev = Number(raw);
  return Number.isFinite(rev) ? rev : undefined;
}

function writeCache(key: string, value: string, rev?: number): void {
  safeStorage.setItem(cacheKey(key), value);
  if (rev != null) safeStorage.setItem(revKey(key), String(rev));
}

function forget(key: string): void {
  safeStorage.removeItem(cacheKey(key));
  safeStorage.removeItem(revKey(key));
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

/** Local change wins per id; values that are not id lists fall back to it too. */
export function mergeValues(serverValue: string, localValue: string): string {
  try {
    const server: unknown = JSON.parse(serverValue);
    const local: unknown = JSON.parse(localValue);
    if (
      Array.isArray(server) &&
      Array.isArray(local) &&
      server.every(isRow) &&
      local.every(isRow)
    ) {
      const byId = new Map<string, { id: string }>();
      for (const row of server) byId.set(row.id, row);
      for (const row of local) byId.set(row.id, row);
      return JSON.stringify([...byId.values()]);
    }
  } catch {
    // Not JSON, or not a list: the local value is the user's latest intent.
  }
  return localValue;
}

function isRow(value: unknown): value is { id: string } {
  return (
    typeof value === "object" &&
    value !== null &&
    "id" in value &&
    typeof (value as { id?: unknown }).id === "string"
  );
}

export function createOcdStorage(baseUrl = ""): StorageDriver {
  const url = (key: string) => `${baseUrl}/api/kv/${encodeURIComponent(key)}`;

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
        if (body.current) writeCache(key, body.current.value, body.current.rev);
        return "conflict";
      }
      if (!response.ok) return new Error(`ocd: PUT ${key} → ${response.status}`);
      const body = (await response.json()) as PutReply;
      return body;
    } catch (error) {
      return error instanceof Error ? error : new Error(String(error));
    }
  }

  async function syncSet(key: string, value: string): Promise<boolean> {
    let payload = value;
    // Two merges are enough for the single-user case; more would mean writers
    // are racing in a tight loop and the queue is the safer place.
    for (let attempt = 0; attempt < 3; attempt += 1) {
      const result = await putOnce(key, payload, readRev(key));
      if (result === "conflict") {
        const current = safeStorage.getItem(cacheKey(key));
        payload = mergeValues(current ?? "null", payload);
        continue;
      }
      if (result instanceof Error) return false;
      writeCache(key, payload, result.rev);
      return true;
    }
    return false;
  }

  async function syncRemove(key: string): Promise<boolean> {
    try {
      const response = await fetch(url(key), {
        method: "DELETE",
        credentials: "include",
      });
      return response.ok || response.status === 404;
    } catch {
      return false;
    }
  }

  async function flush(): Promise<void> {
    const queue = readQueue();
    if (queue.length === 0) return;
    const remaining: Queued[] = [];
    for (const entry of queue) {
      const done =
        entry.op === "set"
          ? await syncSet(entry.key, entry.value)
          : await syncRemove(entry.key);
      if (!done) remaining.push(entry);
    }
    writeQueue(remaining);
  }

  return {
    async get(key) {
      await flush();
      try {
        const response = await fetch(url(key), { credentials: "include" });
        if (response.status === 404) {
          forget(key);
          return null;
        }
        if (!response.ok) throw new Error(`ocd: GET ${key} → ${response.status}`);
        const record = (await response.json()) as KvRecord;
        writeCache(key, record.value, record.rev);
        return record.value;
      } catch {
        return safeStorage.getItem(cacheKey(key));
      }
    },

    async set(key, value) {
      // Write-through first: a closed tab must not lose the drawing.
      writeCache(key, value);
      if (!(await syncSet(key, value))) {
        enqueue({ op: "set", key, value });
      }
    },

    async remove(key) {
      forget(key);
      if (!(await syncRemove(key))) {
        enqueue({ op: "remove", key });
      }
    },
  };
}

import { createOcdStorage, forgetMissing } from "../../examples/ocd-adapter/ocd-storage.ts";
import { settingsSync } from "../lib/settings-sync.ts";
import { sessionExpired } from "./session.ts";
import type { UiRequest } from "./ui-bridge.ts";

/**
 * Keeps open charts in step with the `ocd` server.
 *
 * One websocket per tab. A `{"t":"kv"}` message names a key another device
 * wrote; this refreshes that key from the server and tells the subscribers
 * below, so drawings, the indicator set and the toolbar react without a page
 * reload. On the first connection it pushes the device's existing keys when
 * the server is empty, and downloads the server's keys into the cache.
 *
 * Stops on logout/unmount. Reconnects while the tab stays open.
 */

type KvListener = (key: string) => void;

const listeners = new Set<KvListener>();

/** A paper trade the server pushed: the account it belongs to, its event. */
export interface OcdTrade {
  account: string;
  event: unknown;
}

type TradeListener = (trade: OcdTrade) => void;

/** 51.9: the terminal's handler for `ui_*` requests, set by `UiBridge`. */
let uiHandler: ((request: UiRequest) => Promise<unknown>) | null = null;

export function setUiBridge(handler: ((request: UiRequest) => Promise<unknown>) | null): void {
  uiHandler = handler;
}



const tradeListeners = new Set<TradeListener>();

/**
 * A `{"t":"trade"}` message on the same socket: the lab dashboard and the
 * trading store both need it, and it is not a key.
 */
export function onOcdTrade(listener: TradeListener): () => void {
  tradeListeners.add(listener);
  return () => tradeListeners.delete(listener);
}
const UPLOADED_KEY = "ocd.uploaded";
const RECONNECT_MS = 3_000;

/** Notified after `key` was refreshed from the adapter. */
export function onKvChange(listener: KvListener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function publish(key: string): void {
  for (const listener of [...listeners]) {
    try {
      listener(key);
    } catch (err) {
      console.error("[ocd] kv listener threw", err);
    }
  }
}

/** Keys this device syncs: every per-user `oc_` value plus favourites/prefs. */
export function isSyncedKey(key: string): boolean {
  return key.startsWith("oc_") || key === "watchlist_favorites" || key.startsWith("trader_prefs");
}

/** `https://host:3443` → `wss://host:3443/ws`; empty means the page's origin. */
export function websocketUrl(baseUrl: string): string {
  const origin = baseUrl.trim().replace(/\/+$/, "");
  if (!origin) {
    const secure = window.location.protocol === "https:";
    return `${secure ? "wss" : "ws"}://${window.location.host}/ws`;
  }
  return `${origin.replace(/^http/, "ws")}/ws`;
}

function deviceKeys(): Array<[string, string]> {
  const entries: Array<[string, string]> = [];
  try {
    for (let index = 0; index < window.localStorage.length; index += 1) {
      const key = window.localStorage.key(index);
      if (!key || !isSyncedKey(key)) continue;
      const value = window.localStorage.getItem(key);
      if (value != null) entries.push([key, value]);
    }
  } catch {
    // Blocked storage: nothing to upload.
  }
  return entries;
}

export interface OcdSync {
  /** Resolves after the first pull; the terminal mounts only then. */
  ready: Promise<void>;
  stop: () => void;
}

export function startOcdSync(baseUrl = ""): OcdSync {
  // The adapter is not installed until the terminal mounts, so `userData`
  // cannot see the server here. Pull through the driver directly instead (24.3).
  const remote = createOcdStorage(baseUrl);
  let socket: WebSocket | null = null;

async function answerUi(frame: {
  id: number;
  op?: string;
  command?: string;
  params?: Record<string, unknown>;
}): Promise<void> {
  const reply = (ok: boolean, body: Record<string, unknown>) => {
    if (socket?.readyState !== WebSocket.OPEN) return;
    socket.send(JSON.stringify({ t: "ui_result", id: frame.id, ok, ...body }));
  };
  try {
    if (!uiHandler) {
      throw { code: "no_ui_session", message: "this tab has no terminal bridge" };
    }
    const result = await uiHandler({
      op: frame.op as UiRequest["op"],
      command: frame.command,
      params: frame.params,
    });
    reply(true, { result });
  } catch (error) {
    const coded = (error ?? {}) as { code?: unknown; message?: unknown };
    reply(false, {
      error: {
        code: typeof coded.code === "string" ? coded.code : "ui_failed",
        message:
          typeof coded.message === "string" ? coded.message : String(error),
      },
    });
  }
}

  let stopped = false;
  let retry: ReturnType<typeof setTimeout> | undefined;

  const request = (path: string, init?: RequestInit) =>
    fetch(`${baseUrl}${path}`, { credentials: "include", ...init });

  async function listKeys(): Promise<Array<{ key: string }>> {
    const response = await request("/api/kv?prefix=");
    if (!response.ok) throw new Error(`ocd: list → ${response.status}`);
    return (await response.json()) as Array<{ key: string }>;
  }

  /** First login uploads only what the server does not already have. */
  async function uploadDevice(): Promise<void> {
    try {
      if (safeGet(UPLOADED_KEY) != null) return;
      const existing = new Set((await listKeys()).map((entry) => entry.key));
      for (const [key, value] of deviceKeys()) {
        if (existing.has(key)) continue;
        await request(`/api/kv/${encodeURIComponent(key)}`, {
          method: "PUT",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ value }),
        });
      }
      safeSet(UPLOADED_KEY, "1");
    } catch {
      // Server unreachable; the next connection tries again.
    }
  }

  /** Fetch one key into the device cache the terminal reads synchronously. */
  async function refreshKey(key: string): Promise<string | null> {
    const value = await remote.get(key);
    if (value == null) safeRemove(key);
    else safeSet(key, value);
    return value;
  }

  async function pull(): Promise<void> {
    try {
      for (const { key } of await listKeys()) {
        if (!isSyncedKey(key)) continue;
        // Only an actual change is worth telling subscribers about. Reconnecting
        // used to republish every key, and every subscriber answered by writing
        // its key back — the oc_indicators 409s (28.6).
        const before = safeGet(key);
        const value = await refreshKey(key);
        if (value !== before) publish(key);
      }
    } catch {
      // Offline: the local cache is what the terminal already runs on.
    }
  }

  async function initial(): Promise<void> {
    await uploadDevice();
    await pull();
  }

  function connect(): void {
    if (stopped) return;
    socket = new WebSocket(websocketUrl(baseUrl));
    socket.onopen = () => {
      // A reconnect picks up whatever changed while the socket was down.
      void pull();
    };
    socket.onmessage = (event) => {
      let message: {
        t?: unknown;
        key?: unknown;
        request?: unknown;
        id?: unknown;
        op?: unknown;
        command?: unknown;
        params?: unknown;
      };
      try {
        message = JSON.parse(String(event.data)) as typeof message;
      } catch {
        return;
      }
      if (message.t === "ui" && typeof message.id === "number") {
        void answerUi({
          id: message.id,
          op: typeof message.op === "string" ? message.op : undefined,
          command: typeof message.command === "string" ? message.command : undefined,
          params:
            message.params && typeof message.params === "object"
              ? (message.params as Record<string, unknown>)
              : undefined,
        });
        return;
      }
      if (message.t === "capture" && message.request != null) {
        // The server picks one tab; the renderer is lazy (42.9).
        void import("./captures.ts")
          .then((module) => module.handleCapture(message.request as never, baseUrl))
          .catch((err) => console.error("[ocd] capture", err));
        return;
      }
      if (message.t === "trade") {
        const account = (message as { account?: unknown }).account;
        if (typeof account !== "string") return;
        const trade = { account, event: (message as { event?: unknown }).event };
        for (const listener of [...tradeListeners]) {
          try {
            listener(trade);
          } catch (err) {
            console.error("[ocd] trade listener threw", err);
          }
        }
        return;
      }
      // 69.8: the document itself is fetched, not pushed; a large one would
      // otherwise ride every socket and every tab.
      if (message.t === "settings.changed") {
        const ns = (message as { ns?: unknown }).ns;
        if (typeof ns === "string") void settingsSync.refresh(ns);
        return;
      }
      if (message.t !== "kv" || typeof message.key !== "string") return;
      const key = message.key;
      // The key exists again (or for the first time): a cached 404 must not
      // swallow this read (28.6).
      forgetMissing(key);
      const before = safeGet(key);
      void refreshKey(key).then((value) => {
        // Equal means this tab's own write came back; reloading would drop
        // undo history for a change the user already sees.
        if (value !== before) publish(key);
      });
    };
    socket.onclose = (event) => {
      if (stopped) return;
      // The server closed the socket because the session is gone; reconnecting
      // would only loop. The gate shows the form instead (23.11).
      if (event.code === 4401) {
        sessionExpired();
        return;
      }
      retry = setTimeout(connect, RECONNECT_MS);
    };
  }

  // Pull before the terminal mounts: the provider writes keys on mount, and
  // those writes must see the server's revs (23.6). Resolves even when the
  // server is unreachable, so an offline tab still opens.
  const ready = initial().catch(() => {});
  connect();

  return {
    ready,
    stop: () => {
      stopped = true;
      if (retry != null) clearTimeout(retry);
      socket?.close();
      socket = null;
    },
  };
}

function safeGet(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function safeSet(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Storage disabled: upload runs again next time, which is harmless.
  }
}

function safeRemove(key: string): void {
  try {
    window.localStorage.removeItem(key);
  } catch {
    // Storage disabled: nothing was cached either.
  }
}

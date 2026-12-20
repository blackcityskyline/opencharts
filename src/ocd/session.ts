/**
 * "The session is gone" signal, for every `/api` call and the live socket.
 *
 * The server refuses a request with 401 once the cookie expires. Any 401 from
 * `/api` (except the login attempt itself) means the gate must show the form
 * again; the socket uses the same signal after a 4401 close.
 */

import { settingsSync } from "../lib/settings-sync.ts";

type Listener = () => void;
const listeners = new Set<Listener>();

export function onSessionExpired(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The server no longer accepts this session. */
export function sessionExpired(): void {
  settingsSync.clear();
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch (error) {
      console.error("[ocd] session listener", error);
    }
  }
}

/**
 * Wraps `window.fetch` so every `/api` 401 reaches the gate. A successful
 * login is not a session loss, so `/api/login` is ignored. Returns the undo.
 */
export function guardUnauthorizedResponses(): () => void {
  if (typeof window === "undefined") return () => {};
  const original = window.fetch;
  const wrapped: typeof fetch = async (...args) => {
    const response = await original(...args);
    if (response.status === 401) {
      const url = String(
        typeof args[0] === "string"
          ? args[0]
          : args[0] instanceof URL
            ? args[0]
            : args[0].url,
      );
      if (url.includes("/api/") && !url.includes("/api/login")) sessionExpired();
    }
    return response;
  };
  window.fetch = wrapped;
  return () => {
    if (window.fetch === wrapped) window.fetch = original;
  };
}

/**
 * "The session is gone" signal, for every `/api` call and the live socket.
 *
 * The server refuses a request with 401 once the cookie expires. Any 401 from
 * `/api` (except the login attempt itself) means the gate must show the form
 * again; the socket uses the same signal after a 4401 close.
 */

import { resetOcdStorageState } from "../../examples/ocd-adapter/ocd-storage.ts";
import { settingsSync } from "../lib/settings-sync.ts";
import { reloadKeymap } from "../lib/commands.ts";

type Listener = () => void;
const listeners = new Set<Listener>();

const SESSION_USER_KEY = "ocd.session_user";
/** Per-user settings caches are already keyed by user id; settingsSync owns them. */
const SETTINGS_KEY_PREFIXES = ["oc_settings_cache_v1", "oc_settings_base_v1"];

function readSessionUser(): string | null {
  try {
    return window.localStorage.getItem(SESSION_USER_KEY);
  } catch {
    return null;
  }
}

function writeSessionUser(userId: string): void {
  try {
    window.localStorage.setItem(SESSION_USER_KEY, userId);
  } catch {
    // Storage disabled: cleanup still runs on expiry; the marker only sharpens
    // the user-switch check.
  }
}

/**
 * Drop every piece of per-user browser state that is not keyed by user id.
 * Called on sign-out and when a different user signs in on the same device
 * (70.11). Per-user settings caches are removed through settingsSync.clear().
 */
export function clearUserLocalData(): void {
  try {
    const store = window.localStorage;
    const keys: string[] = [];
    for (let index = 0; index < store.length; index += 1) {
      const key = store.key(index);
      if (
        key &&
        key !== SESSION_USER_KEY &&
        !SETTINGS_KEY_PREFIXES.some((prefix) => key === prefix || key.startsWith(`${prefix}:`))
      ) {
        keys.push(key);
      }
    }
    for (const key of keys) store.removeItem(key);
  } catch {
    // Storage blocked: nothing cached to clear.
  }
  resetOcdStorageState();
  reloadKeymap();
}

/**
 * Bind the browser to the signed-in user. A different user on the same device
 * starts without the previous user's drawings, settings cache or queued
 * writes; the same user keeps their offline cache and queue.
 */
export function beginSession(userId: string | number | null): void {
  const next = userId == null ? null : String(userId);
  const previous = readSessionUser();
  if (next !== null && previous !== null && previous !== next) {
    settingsSync.clear();
    clearUserLocalData();
  }
  if (next !== null) writeSessionUser(next);
  settingsSync.setUser(next);
}

export function onSessionExpired(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Clear per-user browser state on sign-out (no session listeners). */
export function clearSessionLocalState(): void {
  settingsSync.clear();
  clearUserLocalData();
  try {
    window.localStorage.removeItem(SESSION_USER_KEY);
  } catch {
    // Storage disabled: the marker was never persisted.
  }
}

/** The server no longer accepts this session. */
export function sessionExpired(): void {
  clearSessionLocalState();
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch (error) {
      console.error("[ocd] session listener", error);
    }
  }
}

/** Endpoints where a 401 is a wrong supplied secret, not a lost session. */
const WRONG_SECRET_PATHS = new Set([
  "/api/login",
  "/api/trading/unlock",
  "/api/trading/pin",
  "/api/account/password",
]);
const WRONG_SECRET_CODES = new Set(["wrong_pin", "wrong_password", "invalid_token"]);

function pathOf(url: string): string | null {
  try {
    return new URL(url, window.location.origin).pathname;
  } catch {
    return null;
  }
}

async function isWrongSecretResponse(response: Response): Promise<boolean> {
  try {
    const body = (await response.clone().json()) as { error?: { code?: unknown } } | null;
    return typeof body?.error?.code === "string" && WRONG_SECRET_CODES.has(body.error.code);
  } catch {
    return false;
  }
}

/**
 * Wraps `window.fetch` so every `/api` 401 reaches the gate. A successful
 * login and a wrong PIN/password are not session losses, so those endpoints
 * and wrong-secret error codes are ignored. Returns the undo.
 */
export function guardUnauthorizedResponses(
  isSessionActive: () => boolean = () => true,
): () => void {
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
      const path = url.includes("/api/") ? pathOf(url) : null;
      if (
        path !== null &&
        !WRONG_SECRET_PATHS.has(path) &&
        !(await isWrongSecretResponse(response)) &&
        isSessionActive()
      ) {
        sessionExpired();
      }
    }
    return response;
  };
  window.fetch = wrapped;
  return () => {
    if (window.fetch === wrapped) window.fetch = original;
  };
}

/** Read the password from the form DOM, not only React state, so autofill wins. */
export function formPassword(form: HTMLFormElement, fallback = ""): string {
  const value = new FormData(form).get("password");
  return typeof value === "string" ? value : fallback;
}

export interface PasswordLoginResult {
  response: Response;
  body: {
    error?: { message?: string };
    user_id?: unknown;
  } | null;
}

/** The one `/api/login` exchange shared by the gate and the open-network dialog. */
export async function passwordLogin(
  baseUrl: string,
  password: string,
): Promise<PasswordLoginResult> {
  const response = await fetch(`${baseUrl}/api/login`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ password }),
  });
  const body = (await response.json().catch(() => null)) as PasswordLoginResult["body"];
  return { response, body };
}

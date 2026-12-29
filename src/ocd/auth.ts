import { useSyncExternalStore } from "react";

/** 73.17: the auth kind /api/me last reported, kept in one place. */
export type OcdAuth = "session" | "network" | "token" | null;

let auth: OcdAuth = null;
const listeners = new Set<() => void>();

export function openNetworkMessage(): string {
  return "You are on an open network, security settings need a password session";
}

export function authOf(value: unknown): OcdAuth {
  const raw =
    typeof value === "object" && value !== null
      ? (value as { auth?: unknown }).auth
      : value;
  return raw === "session" || raw === "network" || raw === "token" ? raw : null;
}

export function currentAuth(): OcdAuth {
  return auth;
}

export function setAuth(value: unknown): void {
  const next = authOf(value);
  if (next === auth) return;
  auth = next;
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch (error) {
      console.error("[ocd] auth listener", error);
    }
  }
}

function subscribeAuth(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useOcdAuth(): OcdAuth {
  return useSyncExternalStore(subscribeAuth, currentAuth, () => null);
}

/** Read `/api/me` and store only its auth kind (never the IP or a secret). */
export async function refreshAuth(baseUrl = ""): Promise<OcdAuth> {
  try {
    const response = await fetch(`${baseUrl}/api/me`, { credentials: "include" });
    if (!response.ok) {
      setAuth(null);
      return null;
    }
    const body = (await response.json().catch(() => null)) as unknown;
    setAuth(body);
    return currentAuth();
  } catch {
    setAuth(null);
    return null;
  }
}

/** Hide the raw server text for a refusal the notice already explains. */
export function errorText(problem: unknown, fallback = "Request failed"): string {
  if (
    typeof problem === "object" &&
    problem !== null &&
    (problem as { code?: unknown }).code === "session_required"
  ) {
    return "";
  }
  return problem instanceof Error ? problem.message : fallback;
}

import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { toast } from "@/services/toast.ts";
import { onServerAlert } from "./alerts.ts";
import { beginSession, guardUnauthorizedResponses, onSessionExpired } from "./session.ts";
import { startOcdSync } from "./sync.ts";

/**
 * Blocks the terminal until `ocd` has a session.
 *
 * Only rendered when `VITE_OCD=1`. On mount it asks `/api/me`: 200 means the
 * session cookie is valid, 401 shows the password form, and a failed request
 * says the server is unreachable (the static bundle still works, storage does
 * not). The cookie is Secure, so log in over HTTPS.
 */

type Status = "checking" | "syncing" | "ready" | "login" | "offline";

function userIdOf(body: unknown): string | number | null {
  if (!body || typeof body !== "object") return null;
  const value = (body as { user_id?: unknown }).user_id;
  return typeof value === "number" || typeof value === "string" ? value : null;
}

export interface OcdLoginGateProps {
  children: ReactNode;
  /** Empty string for the same origin, or `VITE_OCD_URL` for an absolute one. */
  baseUrl?: string;
}

export function OcdLoginGate({ children, baseUrl = "" }: OcdLoginGateProps) {
  const [status, setStatus] = useState<Status>("checking");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Bumped by Retry: the session check effect depends on it.
  const [attempt, setAttempt] = useState(0);
  const stopSync = useRef<(() => void) | null>(null);
  const mounted = useRef(true);
  // Bumped when a session ends; async sync/login work from before is stale.
  const sessionEpoch = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      stopSync.current?.();
      stopSync.current = null;
    };
  }, []);

  // Every `/api` 401 and a 4401 socket close land on the form again.
  useEffect(() => {
    const restore = guardUnauthorizedResponses();
    const off = onSessionExpired(() => {
      sessionEpoch.current += 1;
      stopSync.current?.();
      stopSync.current = null;
      setStatus("login");
    });
    return () => {
      off();
      restore();
    };
  }, []);

  // Sync first, then mount the terminal: the provider writes keys on mount,
  // and a blind write would overwrite the server (23.6).
  const enter = useCallback(async (epoch: number) => {
    setStatus("syncing");
    if (import.meta.env.VITE_OCD === "1") {
      const sync = startOcdSync(baseUrl);
      stopSync.current = sync.stop;
      await sync.ready;
    }
    if (mounted.current && sessionEpoch.current === epoch) setStatus("ready");
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    const epoch = ++sessionEpoch.current;
    void (async () => {
      try {
        const response = await fetch(`${baseUrl}/api/me`, { credentials: "include" });
        const body = (await response.json().catch(() => null)) as unknown;
        if (cancelled || sessionEpoch.current !== epoch) return;
        if (!response.ok) {
          setStatus("login");
          return;
        }
        const userId = userIdOf(body);
        if (userId !== null) beginSession(userId);
        await enter(epoch);
      } catch {
        if (!cancelled && sessionEpoch.current === epoch) setStatus("offline");
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [baseUrl, enter, attempt]);

  // The server fires alerts, so the toast comes from its event, not from the
  // chart's local crossing detector (20.3).
  useEffect(() => {
    if (status !== "ready") return;
    return onServerAlert((alert) => toast.info("Price alert", alert.message));
  }, [status]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    const epoch = ++sessionEpoch.current;
    try {
      const response = await fetch(`${baseUrl}/api/login`, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ password }),
      });
      const body = (await response.json().catch(() => null)) as {
        error?: { message?: string };
        user_id?: unknown;
      } | null;
      if (sessionEpoch.current !== epoch) return;
      if (response.ok) {
        const userId = userIdOf(body);
        if (userId !== null) beginSession(userId);
        setPassword("");
        await enter(epoch);
        return;
      }
      setError(body?.error?.message ?? "Login failed");
    } catch {
      setError("Server unreachable");
    } finally {
      setBusy(false);
    }
  }

  if (status === "ready") return <>{children}</>;

  return (
    <div className="flex h-full w-full items-center justify-center bg-background text-foreground">
      {status === "checking" || status === "syncing" ? (
        <p className="text-xs text-muted-foreground">
          {status === "syncing" ? "Syncing…" : "Connecting…"}
        </p>
      ) : (
        <form
          onSubmit={submit}
          className="w-80 space-y-3 rounded-lg border border-border bg-card p-5 shadow-lg"
        >
          <h1 className="text-sm font-semibold">Sign in</h1>
          <p className="text-xs text-muted-foreground">
            Drawings and templates are stored on the server. Use HTTPS: the session
            cookie is Secure.
          </p>
          {status === "offline" ? (
            <div className="space-y-3">
              <p className="text-xs text-destructive">Server unreachable.</p>
              <Button
                type="button"
                variant="outline"
                className="w-full"
                onClick={() => {
                  setStatus("checking");
                  setError(null);
                  setAttempt((value) => value + 1);
                }}
              >
                Retry
              </Button>
            </div>
          ) : (
            <>
              <label className="block text-xs" htmlFor="ocd-password">
                Password
              </label>
              <input
                id="ocd-password"
                type="password"
                autoFocus
                autoComplete="current-password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
              />
              {error ? <p className="text-xs text-destructive">{error}</p> : null}
              <Button type="submit" className="w-full" disabled={busy || !password}>
                Log in
              </Button>
            </>
          )}
        </form>
      )}
    </div>
  );
}

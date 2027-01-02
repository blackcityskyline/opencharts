import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { toast } from "@/services/toast.ts";
import { onServerAlert } from "./alerts.ts";
import { setAuth } from "./auth.ts";
import { PasswordForm } from "./PasswordForm.tsx";
import {
  beginSession,
  formPassword,
  guardUnauthorizedResponses,
  onSessionExpired,
  passwordLogin,
} from "./session.ts";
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
  // What the gate currently shows, so a background 401 on the login form is
  // not mistaken for the loss of a session that does not exist.
  const statusRef = useRef<Status>("checking");

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      stopSync.current?.();
      stopSync.current = null;
    };
  }, []);

  useEffect(() => {
    statusRef.current = status;
  }, [status]);

  // Every `/api` 401 and a 4401 socket close land on the form again.
  useEffect(() => {
    const restore = guardUnauthorizedResponses(
      () =>
        statusRef.current !== "login" &&
        statusRef.current !== "checking" &&
        statusRef.current !== "offline",
    );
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
      try {
        await sync.ready;
      } catch (reason) {
        if (mounted.current && sessionEpoch.current === epoch) {
          stopSync.current?.();
          stopSync.current = null;
          setStatus("login");
          setError(
            `Sync failed: ${reason instanceof Error ? reason.message : String(reason)}`,
          );
        }
        return false;
      }
    }
    if (mounted.current && sessionEpoch.current === epoch) {
      setStatus("ready");
      return true;
    }
    return false;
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
        setAuth(body);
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

  async function submit(event?: FormEvent<HTMLFormElement>, typed?: string) {
    event?.preventDefault();
    if (busy) return;
    const value = typed ?? (event ? formPassword(event.currentTarget, password) : password);
    if (!value) return;
    setPassword(value);
    setBusy(true);
    setError(null);
    const epoch = ++sessionEpoch.current;
    try {
      const { response, body } = await passwordLogin(baseUrl, value);
      if (sessionEpoch.current !== epoch) {
        // A stale successful answer must not disappear: ask /api/me whether
        // the new cookie is valid, then enter (or show why it did not).
        if (!response.ok) {
          setStatus("login");
          setError(body?.error?.message ?? "Login failed");
          return;
        }
        try {
          const me = await fetch(`${baseUrl}/api/me`, { credentials: "include" });
          const meBody = (await me.json().catch(() => null)) as unknown;
          if (!me.ok) {
            setAuth(null);
            setStatus("login");
            setError("Login expired; try again");
            return;
          }
          setAuth(meBody);
          const userId = userIdOf(meBody);
          if (userId !== null) beginSession(userId);
          setPassword("");
          const fresh = ++sessionEpoch.current;
          await enter(fresh);
        } catch {
          setStatus("login");
          setError("Server unreachable");
        }
        return;
      }
      if (response.ok) {
        setAuth("session");
        const userId = userIdOf(body);
        if (userId !== null) beginSession(userId);
        setPassword("");
        await enter(epoch);
        return;
      }
      setError(body?.error?.message ?? "Login failed");
    } catch {
      if (sessionEpoch.current === epoch) setError("Server unreachable");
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
          onSubmit={(event) => void submit(event)}
          className="w-80 space-y-3 rounded-panel border border-outline bg-card p-5 shadow-lg"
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
            <PasswordForm
              password={password}
              onPasswordChange={setPassword}
              onSubmit={(value) => void submit(undefined, value)}
              error={error}
              busy={busy}
            />
          )}
        </form>
      )}
    </div>
  );
}

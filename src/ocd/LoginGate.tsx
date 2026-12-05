import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { toast } from "@/services/toast.ts";
import { onServerAlert } from "./alerts.ts";
import { startOcdSync } from "./sync.ts";

/**
 * Blocks the terminal until `ocd` has a session.
 *
 * Only rendered when `VITE_OCD=1`. On mount it asks `/api/me`: 200 means the
 * session cookie is valid, 401 shows the password form, and a failed request
 * says the server is unreachable (the static bundle still works, storage does
 * not). The cookie is Secure, so log in over HTTPS.
 */

type Status = "checking" | "ready" | "login" | "offline";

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

  useEffect(() => {
    let cancelled = false;
    fetch(`${baseUrl}/api/me`, { credentials: "include" })
      .then((response) => {
        if (!cancelled) setStatus(response.ok ? "ready" : "login");
      })
      .catch(() => {
        if (!cancelled) setStatus("offline");
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  // Live sync runs only in an ocd build, and only with a valid session.
  useEffect(() => {
    if (status !== "ready" || import.meta.env.VITE_OCD !== "1") return;
    return startOcdSync(baseUrl);
  }, [status, baseUrl]);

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
    try {
      const response = await fetch(`${baseUrl}/api/login`, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ password }),
      });
      if (response.ok) {
        setPassword("");
        setStatus("ready");
        return;
      }
      const body = (await response.json().catch(() => null)) as {
        error?: { message?: string };
      } | null;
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
      {status === "checking" ? (
        <p className="text-xs text-muted-foreground">Connecting…</p>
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

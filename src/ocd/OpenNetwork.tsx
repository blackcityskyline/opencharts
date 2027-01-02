import { useState } from "react";
import { Button } from "@/components/ui/button";
import { openNetworkMessage, refreshAuth, setAuth } from "./auth.ts";
import { PasswordForm } from "./PasswordForm.tsx";
import { beginSession, formPassword, passwordLogin } from "./session.ts";

/** The one open-network notice and its self-contained password sign-in. */
export function OpenNetworkNotice({
  baseUrl = "",
  onSignedIn,
}: {
  baseUrl?: string;
  onSignedIn?: () => void | Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(typed?: string) {
    const value = typed ?? password;
    if (busy || !value) return;
    setPassword(value);
    setBusy(true);
    setError(null);
    try {
      const { response, body } = await passwordLogin(baseUrl, value);
      if (!response.ok) {
        setError(body?.error?.message ?? "Login failed");
        return;
      }
      const raw = body?.user_id;
      setAuth("session");
      beginSession(typeof raw === "string" || typeof raw === "number" ? raw : null);
      setPassword("");
      setOpen(false);
      await refreshAuth(baseUrl);
      await onSignedIn?.();
    } catch {
      setError("Server unreachable");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      data-open-network-notice
      className="flex flex-wrap items-center justify-between gap-2 rounded-control border border-outline bg-amber-500/10 p-2 text-xs"
    >
      <p>{openNetworkMessage()}</p>
      <Button size="sm" variant="outline" onClick={() => setOpen(true)}>
        Sign in with password
      </Button>
      {open && (
        <div
          className="fixed inset-0 z-[110] flex items-center justify-center bg-black/50 p-4"
          onClick={() => setOpen(false)}
        >
          <div
            role="dialog"
            aria-modal="true"
            aria-labelledby="open-network-sign-in-title"
            className="w-full max-w-md space-y-3 rounded-panel border border-outline bg-card p-4 text-sm shadow-2xl"
            onClick={(event) => event.stopPropagation()}
          >
            <div className="flex items-center justify-between">
              <h2 id="open-network-sign-in-title" className="font-semibold">
                Sign in with password
              </h2>
              <Button variant="ghost" size="sm" onClick={() => setOpen(false)}>
                Close
              </Button>
            </div>
            <form
              onSubmit={(event) => {
                event.preventDefault();
                void submit(formPassword(event.currentTarget, password));
              }}
              className="space-y-2"
            >
              <PasswordForm
                password={password}
                onPasswordChange={setPassword}
                onSubmit={(value) => void submit(value)}
                error={error}
                busy={busy}
              />
            </form>
          </div>
        </div>
      )}
    </div>
  );
}

import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Lock, LockOpen, OctagonX, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import { settingsSync } from "../lib/settings-sync.ts";
import { refreshAuth, useOcdAuth, type OcdAuth } from "./auth.ts";
import { OPEN_CHART_SETTINGS } from "../pages/trading/settings-event.ts";
import { SettingsHub, type SettingsSection } from "../pages/trading/SettingsHub.tsx";
import { OpenNetworkNotice } from "./OpenNetwork.tsx";
import { clearSessionLocalState } from "./session.ts";
import { toast } from "@/services/toast.ts";
import { HARNESS_TLS_NOTE, harnessSnippets } from "./harness-snippets";
import { listProxies, type ProxyProfile } from "./proxies.ts";
import { listSources, type Source } from "./sources.ts";
import { accountApi, type AccountInfo } from "./account.ts";
import {
  accountsApi,
  agentsApi,
  codeOf,
  draftsApi,
  oauthApi,
  scriptsApi,
  tokensApi,
  tradingApi,
  ApiFailure,
  type CtraderFields,
  type OcdAccount,
  type OcdToken,
  type ArmedScript,
  type OrderDraft,
  type ScriptApplyRequest,
  type ScriptSummary,
  type TraderAccount,
  type TradingState,
} from "./trading";

/**
 * The trading guard (docs/ROADMAP.md → 39.6): a lock badge in the toolbar, a
 * kill switch that never needs the PIN, and one settings dialog for accounts
 * and API tokens. Only an ocd build renders anything; the demo and Hyperliquid
 * builds have no `/api/trading` and would show an empty badge.
 *
 * No order UI here: booking trades is the next roadmap section.
 */

const PLATFORMS = ["oanda", "ctrader", "tradelocker", "dxtrade", "matchtrader"] as const;
const MODES = ["demo", "live", "prop"] as const;

export const TRADING_STATE_EVENT = "ocd-trading-state-changed";

type GuardVariant = "full" | "panel" | "topbar";

export function TradingGuard({
  baseUrl,
  selectedSymbol,
  timeframe,
  variant = "full",
}: {
  baseUrl?: string;
  selectedSymbol?: string;
  timeframe?: string;
  variant?: GuardVariant;
}) {
  if (import.meta.env.VITE_OCD !== "1") return null;
  return (
    <Guard
      baseUrl={baseUrl ?? import.meta.env.VITE_OCD_URL?.trim() ?? ""}
      selectedSymbol={selectedSymbol}
      timeframe={timeframe}
      variant={variant}
    />
  );
}

function Guard({
  baseUrl,
  selectedSymbol,
  timeframe,
  variant,
}: {
  baseUrl: string;
  selectedSymbol?: string;
  timeframe?: string;
  variant: GuardVariant;
}) {
  const [state, setState] = useState<TradingState | null>(null);
  const [dialog, setDialog] = useState<"unlock" | null>(null);
  const [hub, setHub] = useState<SettingsSection | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const auth = useOcdAuth();

  const refresh = useCallback(async () => {
    try {
      setState(await tradingApi.state(baseUrl));
    } catch {
      // The API is unreachable: say nothing rather than show a false lock.
      setState(null);
    }
  }, [baseUrl]);

  const notifyChanged = useCallback(() => {
    window.dispatchEvent(new Event(TRADING_STATE_EVENT));
  }, []);

  useEffect(() => {
    let cancelled = false;
    void tradingApi
      .state(baseUrl)
      .then((next) => {
        if (!cancelled) setState(next);
      })
      .catch(() => {
        if (!cancelled) setState(null);
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  useEffect(() => {
    const onChange = () => void refresh();
    window.addEventListener(TRADING_STATE_EVENT, onChange);
    return () => window.removeEventListener(TRADING_STATE_EVENT, onChange);
  }, [refresh]);

  useEffect(() => {
    if (!menuOpen) return;
    const onPointer = (event: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(event.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointer);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  useEffect(() => {
    void refreshAuth(baseUrl);
  }, [baseUrl]);

  if (!state) return null;

  async function signOut() {
    try {
      const response = await fetch(`${baseUrl}/api/logout`, {
        method: "POST",
        credentials: "include",
      });
      if (!response.ok) throw new Error(`Sign out failed (${response.status})`);
      clearSessionLocalState();
      await refreshAuth(baseUrl);
      await refresh();
    } catch (error) {
      toast.error("Sign out failed", messageOf(error));
    }
  }

  const label = state.killSwitch
    ? "Kill switch on"
    : state.unlocked
      ? "Trading unlocked"
      : "Trading locked";
  const glyph = state.killSwitch ? "octagon-x" : state.unlocked ? "lock-open" : "lock";
  const tone = state.killSwitch
    ? "text-destructive"
    : state.unlocked
      ? "text-primary"
      : "text-muted-foreground";

  async function kill() {
    setMenuOpen(false);
    try {
      await tradingApi.kill(baseUrl);
      toast.warning("Kill switch", "Trading stopped for every account");
      await refresh();
      notifyChanged();
    } catch (error) {
      toast.error("Kill switch failed", messageOf(error));
    }
  }

  async function lockNow() {
    setMenuOpen(false);
    try {
      await tradingApi.lock(baseUrl);
      toast.info("Trading locked", "Trading is locked for this browser");
      await refresh();
      notifyChanged();
    } catch (error) {
      toast.error("Lock failed", messageOf(error));
    }
  }

  function openSettings() {
    const event = new CustomEvent(OPEN_CHART_SETTINGS, {
      detail: "accounts",
      cancelable: true,
    });
    window.dispatchEvent(event);
    if (!event.defaultPrevented) setHub("accounts");
  }

  const settingsButton = (
    <button
      type="button"
      aria-label="Trading settings"
      title="Access and trading accounts"
      onClick={openSettings}
      className="rounded-md p-1.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
    >
      <Settings className="h-4 w-4" />
    </button>
  );

  const menu = (
    <div
      role="menu"
      aria-label="Trading lock"
      className={`absolute top-full z-[100] mt-1 w-40 rounded-lg border border-border bg-card py-1 text-xs shadow-xl ${
        variant === "panel" ? "left-0" : "right-0"
      }`}
    >
      <button
        type="button"
        role="menuitem"
        onClick={() => void lockNow()}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-foreground hover:bg-secondary"
      >
        <Lock className="h-3.5 w-3.5" />
        Lock now
      </button>
      <button
        type="button"
        role="menuitem"
        onClick={() => void kill()}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-destructive hover:bg-destructive/15"
      >
        <OctagonX className="h-3.5 w-3.5" />
        Kill switch
      </button>
    </div>
  );

  if (variant === "panel") {
    return (
      <div ref={containerRef} className="relative flex shrink-0 items-center">
        <button
          type="button"
          aria-label={label}
          title={label}
          aria-haspopup={state.killSwitch || state.unlocked ? "menu" : "dialog"}
          aria-expanded={menuOpen || undefined}
          data-glyph={glyph}
          onClick={() => {
            if (!state.killSwitch && !state.unlocked) setDialog("unlock");
            else setMenuOpen((open) => !open);
          }}
          className={`flex items-center rounded-md p-1 hover:bg-secondary ${tone}`}
        >
          {state.killSwitch ? (
            <OctagonX className="h-4 w-4" />
          ) : state.unlocked ? (
            <LockOpen className="h-4 w-4" />
          ) : (
            <Lock className="h-4 w-4" />
          )}
        </button>
        {menuOpen && menu}
        {dialog === "unlock" && (
          <UnlockDialog
            baseUrl={baseUrl}
            pinSet={state.pinSet}
            auth={auth}
            onClose={() => setDialog(null)}
            onDone={async () => {
              setDialog(null);
              await refresh();
              notifyChanged();
            }}
          />
        )}
      </div>
    );
  }

  if (variant === "topbar") {
    return (
      <div ref={containerRef} className="relative flex shrink-0 items-center gap-0.5">
        {state.killSwitch && (
          <button
            type="button"
            aria-label="Kill switch on"
            title="Kill switch on"
            aria-haspopup="menu"
            aria-expanded={menuOpen || undefined}
            data-glyph="octagon-x"
            onClick={() => setMenuOpen((open) => !open)}
            className="rounded-md p-1.5 text-destructive hover:bg-secondary"
          >
            <OctagonX className="h-4 w-4" />
          </button>
        )}
        {settingsButton}
        {menuOpen && menu}
        {hub && (
          <SettingsHub
            open
            initialSection={hub}
            onClose={() => setHub(null)}
            baseUrl={baseUrl}
            selectedSymbol={selectedSymbol}
            timeframe={timeframe}
            onTradingChanged={refresh}
            onSignOut={signOut}
          />
        )}
      </div>
    );
  }

  return (
    <div ref={containerRef} className="relative flex shrink-0 items-center gap-0.5">
      <button
        type="button"
        aria-label={label}
        title={label}
        data-glyph={glyph}
        onClick={() => setDialog(dialog === "unlock" ? null : "unlock")}
        className={`flex items-center gap-1 rounded-md px-1.5 py-1.5 hover:bg-secondary ${tone}`}
      >
        {state.killSwitch ? (
          <OctagonX className="h-4 w-4" />
        ) : state.unlocked ? (
          <LockOpen className="h-4 w-4" />
        ) : (
          <Lock className="h-4 w-4" />
        )}
      </button>
      <button
        type="button"
        aria-label="Kill switch"
        title="Kill switch: stop every trade now"
        onClick={() => void kill()}
        className="rounded-md p-1.5 text-muted-foreground hover:bg-destructive/15 hover:text-destructive"
      >
        <OctagonX className="h-4 w-4" />
      </button>
      {settingsButton}

      {dialog === "unlock" && (
        <UnlockDialog
          baseUrl={baseUrl}
          pinSet={state.pinSet}
          auth={auth}
          onClose={() => setDialog(null)}
          onDone={async () => {
            setDialog(null);
            await refresh();
            notifyChanged();
          }}
        />
      )}
      {hub && (
        <SettingsHub
          open
          initialSection={hub}
          onClose={() => setHub(null)}
          baseUrl={baseUrl}
          selectedSymbol={selectedSymbol}
          timeframe={timeframe}
          onTradingChanged={refresh}
          onSignOut={signOut}
        />
      )}
    </div>
  );
}

function messageOf(error: unknown): string {
  // The open-network notice with its button is the one presentation of this
  // refusal; callers must not also print the raw server text.
  if (codeOf(error) === "session_required") return "";
  return error instanceof Error ? error.message : "Request failed";
}

/** A wrong PIN is a refusal inside the dialog, not a lost session. */
function pinErrorText(error: unknown): string {
  const failure = error instanceof ApiFailure ? error : null;
  if (failure?.status === 429 || failure?.code === "too_many_attempts") {
    return "too many attempts, retry in ten minutes";
  }
  const message = error instanceof Error ? error.message : "Request failed";
  if (failure?.code === "wrong_pin" || /wrong (?:current )?pin/i.test(message)) {
    return failure?.attemptsLeft != null
      ? `wrong PIN, ${failure.attemptsLeft} attempts left`
      : "wrong PIN";
  }
  return messageOf(error);
}

function PinPrompt({
  baseUrl,
  pinSet,
  auth,
  onClose,
  onDone,
}: {
  baseUrl: string;
  pinSet: boolean;
  auth: OcdAuth;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  const [pin, setPin] = useState("");
  const [repeatPin, setRepeatPin] = useState("");
  const [busy, setBusy] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const pinInput = useRef<HTMLInputElement>(null);
  const repeatInput = useRef<HTMLInputElement>(null);
  const mismatch =
    !pinSet && (pin.length > 0 || repeatPin.length > 0) && pin !== repeatPin;
  const shownError = mismatch ? "PINs do not match" : errorText;

  async function submit(event: FormEvent) {
    event.preventDefault();
    const visiblePin = pinInput.current?.value ?? pin;
    const visibleRepeat = repeatInput.current?.value ?? repeatPin;
    if (!pinSet && visiblePin !== visibleRepeat) {
      setErrorText("PINs do not match");
      return;
    }
    if (visiblePin.length < 6) {
      setErrorText("the PIN must be at least 6 digits");
      return;
    }
    setBusy(true);
    setErrorText(null);
    try {
      if (pinSet) {
        await tradingApi.unlock(baseUrl, visiblePin);
        toast.success("Trading unlocked", "It locks again when idle");
      } else {
        await tradingApi.setPin(baseUrl, visiblePin);
        toast.success("PIN saved", "Unlock trading with it");
      }
      setPin("");
      setRepeatPin("");
      await onDone();
    } catch (error) {
      const text = pinErrorText(error);
      setErrorText(text);
      toast.error(pinSet ? "Unlock failed" : "PIN refused", text);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="flex items-center justify-between">
        <h2 className="font-semibold">{pinSet ? "Unlock trading" : "Set a trading PIN"}</h2>
        <Button variant="ghost" size="sm" onClick={onClose}>
          Close
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {pinSet
          ? "The PIN unlocks trading for this browser. It locks again after a period of inactivity."
          : "Six or more digits. The PIN is hashed on the server; only this browser may unlock trading."}
      </p>
      {auth === "network" ? (
        <OpenNetworkNotice baseUrl={baseUrl} />
      ) : (
        <form onSubmit={submit} className="space-y-2">
          <label className="block text-xs font-medium" htmlFor="trading-pin">
            PIN
          </label>
          <input
            ref={pinInput}
            id="trading-pin"
            type="password"
            inputMode="numeric"
            autoComplete="off"
            value={pin}
            onChange={(event) => {
              setPin(event.target.value);
              if (errorText) setErrorText(null);
            }}
            className="w-full rounded-md border border-border bg-background px-2 py-1.5 font-mono text-base tracking-widest"
          />
          {!pinSet && (
            <>
              <label className="block text-xs font-medium" htmlFor="trading-pin-repeat">
                Repeat PIN
              </label>
              <input
                ref={repeatInput}
                id="trading-pin-repeat"
                type="password"
                inputMode="numeric"
                autoComplete="off"
                value={repeatPin}
                onChange={(event) => {
                  setRepeatPin(event.target.value);
                  if (errorText) setErrorText(null);
                }}
                className="w-full rounded-md border border-border bg-background px-2 py-1.5 font-mono text-base tracking-widest"
              />
            </>
          )}
          <div className="flex justify-end gap-2">
            <Button
              type="submit"
              size="sm"
              loading={busy}
              disabled={busy || (pinSet ? pin.length < 6 : mismatch)}
            >
              {pinSet ? "Unlock" : "Set PIN"}
            </Button>
          </div>
          {shownError && (
            <p role="alert" className="text-xs text-destructive">
              {shownError}
            </p>
          )}
        </form>
      )}
    </>
  );
}

function UnlockDialog({
  baseUrl,
  pinSet,
  auth,
  onClose,
  onDone,
}: {
  baseUrl: string;
  pinSet: boolean;
  auth: OcdAuth;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  return (
    <div
      role="dialog"
      aria-modal="true"
      className="fixed inset-0 z-[95] flex items-center justify-center bg-black/50 p-4"
      onClick={onClose}
    >
      <div
        className="w-full max-w-md space-y-3 rounded-lg border border-border bg-card p-4 text-sm shadow-2xl"
        onClick={(event) => event.stopPropagation()}
      >
        <PinPrompt
          baseUrl={baseUrl}
          pinSet={pinSet}
          auth={auth}
          onClose={onClose}
          onDone={onDone}
        />
      </div>
    </div>
  );
}

/** The server's PIN rule (digits, six or more); the button only mirrors it. */
const PIN = /^\d{6,}$/;

/** 69.9: who I am, my password and PIN, every session of mine, and my data. */
export function AccountTab({
  baseUrl,
  pinSet,
  onChanged,
}: {
  baseUrl: string;
  pinSet: boolean;
  onChanged: () => Promise<void>;
}) {
  const [info, setInfo] = useState<AccountInfo | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [pin, setPin] = useState("");
  const [currentPin, setCurrentPin] = useState("");
  const [error, setError] = useState("");

  const load = useCallback(async () => {
    try {
      setInfo(await accountApi.get(baseUrl));
    } catch (failure) {
      setError(messageOf(failure));
    }
  }, [baseUrl]);

  useEffect(() => {
    // `load` sets state after its own await, never inside this effect.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    void load();
  }, [load]);

  async function revoke(id: string) {
    setBusy(id);
    setError("");
    try {
      await accountApi.revoke(baseUrl, id);
      if (info?.sessions.find((session) => session.id === id)?.current) {
        // This very session is gone; clear its cached settings before reload.
        settingsSync.clear();
        window.location.reload();
        return;
      }
      await load();
    } catch (failure) {
      setError(messageOf(failure));
    } finally {
      setBusy(null);
    }
  }

  async function savePassword(event: FormEvent) {
    event.preventDefault();
    setBusy("password");
    setError("");
    try {
      await accountApi.changePassword(baseUrl, current, next);
      setCurrent("");
      setNext("");
      toast.success("Password changed", "Every other session was signed out.");
      await load();
    } catch (failure) {
      setError(messageOf(failure));
    } finally {
      setBusy(null);
    }
  }

  async function savePin(event: FormEvent) {
    event.preventDefault();
    setBusy("pin");
    setError("");
    try {
      await tradingApi.setPin(baseUrl, pin, pinSet ? currentPin : undefined);
      setPin("");
      setCurrentPin("");
      // The guard owns `pinSet`; without this the next change hides the
      // "current PIN" field and the server refuses for a missing one.
      await onChanged();
      toast.success(pinSet ? "PIN changed" : "PIN set", "Six or more digits.");
    } catch (failure) {
      setError(pinErrorText(failure));
    } finally {
      setBusy(null);
    }
  }

  async function exportMine() {
    setBusy("export");
    setError("");
    try {
      const response = await fetch(`${baseUrl}/api/journal/export`, {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ format: "obsidian", filters: {}, includeSettings: true }),
      });
      if (!response.ok) throw new Error(`export → ${response.status}`);
      const url = URL.createObjectURL(await response.blob());
      const link = document.createElement("a");
      link.href = url;
      link.download = "opencharts-export.zip";
      link.click();
      URL.revokeObjectURL(url);
    } catch (failure) {
      setError(messageOf(failure));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="space-y-4 text-xs">
      <p>
        Signed in as <span className="font-medium">{info?.name ?? "…"}</span>
      </p>

      <section className="space-y-1">
        <h3 className="font-medium">Sessions and devices</h3>
        {info === null && <p className="text-muted-foreground">Loading…</p>}
        {info?.sessions.map((session) => (
          <div
            key={session.id}
            className="flex items-center justify-between gap-2 rounded-md border border-border p-2"
          >
            <span>
              {session.current ? "This device" : "Another session"} · signed in{" "}
              {new Date(session.created * 1000).toLocaleString()} · expires{" "}
              {new Date(session.expires * 1000).toLocaleDateString()}
            </span>
            <Button
              size="sm"
              variant="outline"
              loading={busy === session.id}
              onClick={() => void revoke(session.id)}
            >
              {session.current ? "Sign out" : "Revoke"}
            </Button>
          </div>
        ))}
      </section>

      <form className="space-y-2 rounded-md border border-border/60 bg-background/30 p-3" onSubmit={savePassword}>
        <h3 className="font-medium">Password</h3>
        <div className="flex flex-wrap items-center gap-1">
          <input
            aria-label="Current password"
            type="password"
            autoComplete="current-password"
            className="h-7 w-36 rounded border border-border bg-background px-1"
            value={current}
            onChange={(event) => setCurrent(event.target.value)}
          />
          <input
            aria-label="New password"
            type="password"
            autoComplete="new-password"
            className="h-7 w-36 rounded border border-border bg-background px-1"
            value={next}
            onChange={(event) => setNext(event.target.value)}
          />
          <Button
            size="sm"
            type="submit"
            loading={busy === "password"}
            disabled={current.length === 0 || next.length < 8}
          >
            Change
          </Button>
        </div>
        <p className="text-muted-foreground">
          At least eight characters. Changing it signs every other session out.
        </p>
      </form>

      <form className="space-y-2 rounded-md border border-border/60 bg-background/30 p-3" onSubmit={savePin}>
        <h3 className="font-medium">Trading PIN</h3>
        <div className="flex flex-wrap items-center gap-1">
          {pinSet && (
            <input
              aria-label="Current PIN"
              type="password"
              autoComplete="off"
              className="h-7 w-28 rounded border border-border bg-background px-1"
              value={currentPin}
              onChange={(event) => setCurrentPin(event.target.value)}
            />
          )}
          <input
            aria-label="New PIN"
            type="password"
            autoComplete="off"
            className="h-7 w-28 rounded border border-border bg-background px-1"
            value={pin}
            onChange={(event) => setPin(event.target.value)}
          />
          <Button
            size="sm"
            type="submit"
            loading={busy === "pin"}
            disabled={!PIN.test(pin) || (pinSet && !PIN.test(currentPin))}
          >
            {pinSet ? "Change PIN" : "Set PIN"}
          </Button>
        </div>
        <p className="text-muted-foreground">
          Six or more digits. It never syncs between devices and is never exported.
        </p>
      </form>

      <section className="space-y-1">
        <h3 className="font-medium">Export</h3>
        <Button size="sm" variant="outline" loading={busy === "export"} onClick={() => void exportMine()}>
          Export my data
        </Button>
        <p className="text-muted-foreground">
          Your journal and settings documents as a zip. Secrets are never in it.
        </p>
      </section>

      {error.length > 0 && <p className="text-destructive">{error}</p>}
    </div>
  );
}

/** 51.7: drafts an agent proposed, and the sheet the owner confirms them in.
 * The server owns expiry, caps and the live PIN; this list only shows what
 * `GET /api/trading/drafts` returns and sends the owner's answer back. */
/** 73.10: owner-session screen for agent script apply requests. */
export function ScriptRequestsTab({
  baseUrl,
  selectedSymbol,
  timeframe,
}: {
  baseUrl: string;
  selectedSymbol?: string;
  timeframe?: string;
}) {
  const [requests, setRequests] = useState<ScriptApplyRequest[] | null>(null);
  const [scripts, setScripts] = useState<ScriptSummary[] | null>(null);
  const [armed, setArmed] = useState<Record<string, ArmedScript>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [busyArm, setBusyArm] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [alertsError, setAlertsError] = useState("");

  const load = useCallback(async () => {
    try {
      setRequests(await scriptsApi.list(baseUrl));
    } catch (failure) {
      setError(messageOf(failure));
      setRequests([]);
    }
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    void scriptsApi
      .list(baseUrl)
      .then((rows) => {
        if (!cancelled) setRequests(rows);
      })
      .catch((failure) => {
        if (!cancelled) {
          setError(messageOf(failure));
          setRequests([]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  const loadServer = useCallback(async () => {
    try {
      const [list, state] = await Promise.all([
        scriptsApi.listScripts(baseUrl),
        scriptsApi.armed(baseUrl),
      ]);
      setScripts(list);
      setArmed(Object.fromEntries(state.armed.map((row) => [row.scriptId, row])));
      setAlertsError("");
    } catch (failure) {
      setAlertsError(messageOf(failure));
      setScripts([]);
      setArmed({});
    }
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    void Promise.all([scriptsApi.listScripts(baseUrl), scriptsApi.armed(baseUrl)])
      .then(([list, state]) => {
        if (cancelled) return;
        setScripts(list);
        setArmed(Object.fromEntries(state.armed.map((row) => [row.scriptId, row])));
        setAlertsError("");
      })
      .catch((failure) => {
        if (cancelled) return;
        setAlertsError(messageOf(failure));
        setScripts([]);
        setArmed({});
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  async function toggleArm(script: ScriptSummary) {
    const current = armed[script.id];
    const enabled = !current?.armOnServer && !script.armOnServer;
    setBusyArm(script.id);
    setAlertsError("");
    try {
      const updated = await scriptsApi.arm(
        baseUrl,
        script.id,
        enabled
          ? {
              enabled: true,
              symbol: selectedSymbol ?? "",
              interval: timeframe ?? "1m",
              inputs: {},
            }
          : { enabled: false },
      );
      setArmed((rows) => {
        const next = { ...rows };
        if (updated.armOnServer) next[script.id] = updated;
        else delete next[script.id];
        return next;
      });
      setScripts((rows) =>
        (rows ?? []).map((row) =>
          row.id === script.id ? { ...row, armOnServer: updated.armOnServer } : row,
        ),
      );
    } catch (failure) {
      setAlertsError(messageOf(failure));
    } finally {
      setBusyArm(null);
    }
  }

  async function resolve(request: ScriptApplyRequest, action: "confirm" | "reject") {
    setBusy(request.id);
    setError("");
    try {
      if (action === "confirm") {
        await scriptsApi.confirm(baseUrl, request.id);
        toast.success(
          "Script applied",
          `${request.scriptName} #${request.version} is now applied`,
        );
      } else {
        await scriptsApi.reject(baseUrl, request.id);
        toast.info("Script request rejected", `${request.scriptName} #${request.version}`);
      }
      setRequests((rows) => (rows ?? []).filter((row) => row.id !== request.id));
    } catch (failure) {
      setError(messageOf(failure));
      const code = codeOf(failure);
      if (code === "not_pending" || code === "not_found") {
        setRequests((rows) => (rows ?? []).filter((row) => row.id !== request.id));
      }
    } finally {
      setBusy(null);
    }
  }

  const when = (createdAt: number): string =>
    createdAt > 0 ? new Date(createdAt * 1000).toLocaleString() : "unknown time";

  return (
    <div className="space-y-4" data-script-requests>
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold">Script requests</h3>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => {
            void load();
            void loadServer();
          }}
        >
          Refresh
        </Button>
      </div>
      {error && (
        <p
          data-script-requests-error
          role="alert"
          className="rounded-md border border-destructive/40 bg-destructive/10 px-2 py-1 text-xs"
        >
          {error}
        </p>
      )}
      {requests === null && (
        <p className="p-2 text-xs text-muted-foreground">Loading script requests…</p>
      )}
      {requests !== null && requests.length === 0 && (
        <p className="p-2 text-xs text-muted-foreground">No script requests waiting.</p>
      )}
      {requests?.map((request) => (
        <div
          key={request.id}
          data-script-request={request.id}
          className="rounded-md border border-border p-2"
        >
          <div className="flex items-center justify-between gap-2">
            <span className="font-mono text-xs font-medium">
              {request.scriptName} · #{request.version}
            </span>
            <span className="text-[11px] text-muted-foreground">{when(request.createdAt)}</span>
          </div>
          <p className="text-xs text-muted-foreground">
            Requested by {request.origin} · against applied version{" "}
            {request.fromVersion ?? "none"}
          </p>
          <div
            data-request-diff
            className="mt-1 rounded border border-border bg-background py-1 font-mono text-[11px] leading-5"
          >
            {request.diff.lines.length === 0 ? (
              <p className="px-2 text-muted-foreground">No textual changes.</p>
            ) : (
              request.diff.lines.map((line, index) => (
                <div
                  key={index}
                  data-diff-added={line.op === "add" ? "" : undefined}
                  data-diff-removed={line.op === "remove" ? "" : undefined}
                  className={
                    line.op === "add"
                      ? "bg-emerald-500/10 px-2 text-emerald-300"
                      : "bg-red-500/10 px-2 text-red-300"
                  }
                >
                  {line.op === "add" ? "+ " : "- "}
                  {line.text}
                </div>
              ))
            )}
          </div>
          <div className="mt-2 flex justify-end gap-1">
            <Button
              size="sm"
              variant="outline"
              loading={busy === request.id}
              onClick={() => void resolve(request, "reject")}
            >
              Reject
            </Button>
            <Button
              size="sm"
              loading={busy === request.id}
              onClick={() => void resolve(request, "confirm")}
            >
              Confirm
            </Button>
          </div>
        </div>
      ))}
      <div className="space-y-2 border-t border-border pt-2" data-script-server-alerts>
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-xs font-semibold">Server script alerts</h3>
          <span className="text-[11px] text-muted-foreground">
            Bar close only · {selectedSymbol || "no chart symbol"}
          </span>
        </div>
        {alertsError && (
          <p
            data-script-alerts-error
            role="alert"
            className="rounded-md border border-destructive/40 bg-destructive/10 px-2 py-1 text-xs"
          >
            {alertsError}
          </p>
        )}
        {scripts === null && (
          <p className="p-2 text-xs text-muted-foreground">Loading server scripts…</p>
        )}
        {scripts !== null && scripts.length === 0 && (
          <p className="p-2 text-xs text-muted-foreground">No server scripts.</p>
        )}
        {scripts?.map((script) => {
          const arm = armed[script.id];
          const checked = Boolean(arm?.armOnServer ?? script.armOnServer);
          const lastRunAt = arm?.lastRunAt ?? script.armLastRunAt;
          const lastDurationMs = arm?.lastDurationMs ?? script.armLastDurationMs;
          const lastError = arm?.lastError ?? script.armLastError;
          return (
            <div
              key={script.id}
              data-script-alert-row={script.id}
              className="rounded-md border border-border p-2"
            >
              <div className="flex items-center justify-between gap-2">
                <label className="inline-flex items-center gap-1 text-xs">
                  <input
                    type="checkbox"
                    aria-label={`Arm ${script.name} on server`}
                    checked={checked}
                    disabled={busyArm === script.id}
                    onChange={() => void toggleArm(script)}
                  />
                  <span>{script.name}</span>
                </label>
                <span className="flex items-center gap-2 text-[11px] text-muted-foreground">
                  {lastRunAt != null && (
                    <span data-script-alert-last-run>
                      {new Date(lastRunAt * 1000).toLocaleString()}
                    </span>
                  )}
                  {lastDurationMs != null && (
                    <span data-script-alert-duration>{lastDurationMs} ms</span>
                  )}
                </span>
              </div>
              {lastError && (
                <p data-script-alert-error className="mt-1 text-[11px] text-destructive">
                  {lastError}
                </p>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function DraftsTab({
  baseUrl,
  pinSet,
  auth,
  onChanged,
}: {
  baseUrl: string;
  pinSet: boolean;
  auth: OcdAuth;
  onChanged: () => Promise<void>;
}) {
  const [drafts, setDrafts] = useState<OrderDraft[] | null>(null);
  // The sheet is derived from the polled list: a Telegram confirm makes a stale
  // snapshot offer Confirm on a draft that is already gone.
  const [sheetId, setSheetId] = useState<string | null>(null);
  const [unlocking, setUnlocking] = useState<OrderDraft | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setDrafts((await draftsApi.list(baseUrl)).drafts);
    } catch (error) {
      toast.error("Drafts", messageOf(error));
      setDrafts([]);
    }
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    // A draft lives 15 minutes; a slow poll keeps the countdown honest
    // without streaming.
    const tick = () => {
      void draftsApi
        .list(baseUrl)
        .then((next) => {
          if (!cancelled) setDrafts(next.drafts);
        })
        .catch(() => {
          if (!cancelled) setDrafts([]);
        });
    };
    tick();
    const timer = setInterval(tick, 15_000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [baseUrl]);

  async function resolve(draft: OrderDraft, action: "confirm" | "reject") {
    setBusy(draft.id);
    try {
      if (action === "confirm") {
        await draftsApi.confirm(baseUrl, draft);
        toast.success("Draft placed", `${draft.side} ${draft.lots} ${draft.symbol}`);
      } else {
        await draftsApi.reject(baseUrl, draft);
        toast.info("Draft rejected", `${draft.side} ${draft.lots} ${draft.symbol}`);
      }
      setSheetId(null);
      await onChanged();
    } catch (error) {
      // A live account needs the PIN; the server's `locked` is the gate.
      if (action === "confirm" && codeOf(error) === "locked") {
        setUnlocking(draft);
      } else {
        toast.error(action === "confirm" ? "Confirm failed" : "Reject failed", messageOf(error));
      }
    } finally {
      setBusy(null);
      await load();
    }
  }

  const sheet = drafts?.find((draft) => draft.id === sheetId) ?? null;

  return (
    <div className="space-y-3">
      {drafts === null && (
        <p className="p-2 text-xs text-muted-foreground">Loading drafts…</p>
      )}
      {drafts?.length === 0 && (
        <p className="p-2 text-xs text-muted-foreground">No drafts waiting for you.</p>
      )}
      {drafts !== null && drafts.length > 0 && (
        <p className="text-xs text-muted-foreground">
          An agent proposed these. Each expires 15 minutes after it was written.
        </p>
      )}
      {drafts?.map((draft) => (
        <div key={draft.id} className="rounded-md border border-border p-2">
          <div className="flex items-center justify-between gap-2">
            <span className="font-mono text-xs font-medium">
              {draft.symbol} · {draft.side} {draft.lots}
            </span>
            <span className="text-xs text-muted-foreground">
              {draft.accountLabel ?? draft.accountId}
            </span>
          </div>
          <p className="text-xs text-muted-foreground">
            {draft.kind} · entry {priceText(draft.price)} · stop {priceText(draft.stop)} · take{" "}
            {priceText(draft.take)}
          </p>
          <p className="text-xs text-muted-foreground">
            Risk {moneyText(draft.riskMoney)} ({percentText(draft.riskPercent)}) · expires in{" "}
            {expiresText(draft.expiresAt)}
          </p>
          {draft.note.trim().length > 0 && (
            <p className="mt-1 whitespace-pre-wrap text-xs">{draft.note}</p>
          )}
          <div className="mt-2 flex justify-end gap-1">
            <Button
              size="sm"
              variant="outline"
              loading={busy === draft.id}
              onClick={() => void resolve(draft, "reject")}
            >
              Reject
            </Button>
            <Button size="sm" onClick={() => setSheetId(draft.id)}>
              Review
            </Button>
          </div>
        </div>
      ))}

      {sheet && (
        <section
          role="region"
          aria-labelledby="draft-sheet-title"
          className="space-y-3 rounded-md border border-border bg-background/40 p-3 text-sm"
        >
          <div className="flex items-center justify-between">
            <h2 id="draft-sheet-title" className="font-semibold">
              {sheet.symbol} · {sheet.side} {sheet.lots}
            </h2>
            <Button variant="ghost" size="sm" onClick={() => setSheetId(null)}>
              Close
            </Button>
          </div>
          <dl className="grid grid-cols-2 gap-x-3 gap-y-1 text-xs">
            <Field label="Account" value={sheet.accountLabel ?? sheet.accountId} />
            <Field label="Agent" value={sheet.origin} />
            <Field label="Type" value={sheet.kind} />
            <Field label="Size" value={`${sheet.lots} lots`} />
            <Field label="Entry" value={priceText(sheet.price)} mono />
            <Field label="Stop" value={priceText(sheet.stop)} mono />
            <Field label="Take" value={priceText(sheet.take)} mono />
            <Field
              label="Risk"
              value={`${moneyText(sheet.riskMoney)} (${percentText(sheet.riskPercent)})`}
            />
            <Field label="Expires" value={`in ${expiresText(sheet.expiresAt)}`} />
          </dl>
          {sheet.note.trim().length > 0 && (
            <p className="whitespace-pre-wrap rounded-md bg-secondary/60 p-2 text-xs">
              {sheet.note}
            </p>
          )}
          <p className="text-xs text-muted-foreground">
            Confirming places the order on {sheet.accountLabel ?? sheet.accountId}. A live account
            asks for the trading PIN.
          </p>
          <div className="flex justify-end gap-2">
            <Button
              variant="outline"
              size="sm"
              loading={busy === sheet.id}
              onClick={() => void resolve(sheet, "reject")}
            >
              Reject
            </Button>
            <Button
              size="sm"
              loading={busy === sheet.id}
              onClick={() => void resolve(sheet, "confirm")}
            >
              Confirm
            </Button>
          </div>
        </section>
      )}

      {unlocking && (
        <div
          data-draft-pin
          className="space-y-3 rounded-md border border-border bg-background/40 p-3 text-sm"
        >
          <PinPrompt
            baseUrl={baseUrl}
            pinSet={pinSet}
            auth={auth}
            onClose={() => setUnlocking(null)}
            onDone={async () => {
              const draft = unlocking;
              setUnlocking(null);
              if (draft) {
                await onChanged();
                await resolve(draft, "confirm");
              }
            }}
          />
        </div>
      )}
    </div>
  );
}

function Field({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className={mono ? "font-mono" : undefined}>{value}</dd>
    </>
  );
}

function priceText(value: number | null): string {
  return value === null ? "market" : value.toFixed(5);
}

function moneyText(value: number | null): string {
  return value === null ? "not measured" : value.toFixed(2);
}

function percentText(value: number | null): string {
  return value === null ? "not measured" : `${value.toFixed(2)}%`;
}

function expiresText(expiresAt: number): string {
  const seconds = Math.max(0, expiresAt - Math.floor(Date.now() / 1000));
  const minutes = Math.ceil(seconds / 60);
  return `${minutes} min`;
}

/**
 * 66.5: an account's route. A live account's change asks for the PIN; the
 * server decides, this only sends what the owner typed.
 */
function RouteEditor({
  baseUrl,
  account,
  proxies,
  onSaved,
}: {
  baseUrl: string;
  account: OcdAccount;
  proxies: ProxyProfile[];
  onSaved: () => Promise<void> | void;
}) {
  const [choice, setChoice] = useState(account.proxyId ?? "");
  const [fallback, setFallback] = useState(account.fallbackDirect ?? false);
  const [pin, setPin] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  async function save() {
    setError("");
    setSaving(true);
    try {
      await accountsApi.setRoute(baseUrl, account.id, {
        proxyId: choice,
        fallbackDirect: fallback,
        ...(pin ? { pin } : {}),
      });
      setPin("");
      await onSaved();
    } catch (failure) {
      setError(pinErrorText(failure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="mt-1 space-y-1 rounded border border-border/40 px-1.5 py-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="text-[11px] text-muted-foreground">route</span>
        <select
          aria-label={`Route for ${account.label}`}
          className="h-6 rounded border border-border bg-background px-1 text-[11px]"
          value={choice}
          onChange={(event) => setChoice(event.target.value)}
        >
          <option value="">Global default</option>
          <option value="direct">Direct</option>
          {proxies.map((proxy) => (
            <option key={proxy.id} value={proxy.id}>
              {proxy.name} ({proxy.kind})
            </option>
          ))}
          {account.proxyUsed && !proxies.some((proxy) => proxy.id === account.proxyUsed) && (
            <option value={account.proxyId ?? ""}>Missing — {account.proxyUsed}</option>
          )}
        </select>
        <label className="flex items-center gap-1 text-[11px] text-muted-foreground">
          <input
            type="checkbox"
            aria-label={`Fallback direct for ${account.label}`}
            checked={fallback}
            onChange={(event) => setFallback(event.target.checked)}
          />
          fallback direct
        </label>
        <input
          aria-label={`PIN for ${account.label}`}
          type="password"
          autoComplete="off"
          className="h-6 w-24 rounded border border-border bg-background px-1 text-[11px]"
          placeholder="PIN (live)"
          value={pin}
          onChange={(event) => setPin(event.target.value)}
        />
        <Button size="sm" variant="outline" disabled={saving} onClick={() => void save()}>
          {saving ? "Saving…" : "Save route"}
        </Button>
      </div>
      <p className="text-[11px] text-muted-foreground">
        A changed connection address can be a rule matter for some firms, and using a proxy to
        get around a regional restriction may break that provider&apos;s own terms. The terminal
        does not check or decide that. A live account needs the trading PIN.
      </p>
      {error && <p className="text-[11px] text-red-500">{error}</p>}
    </div>
  );
}

export function AccountsTab({ baseUrl }: { baseUrl: string }) {
  const [accounts, setAccounts] = useState<OcdAccount[] | null>(null);
  const [proxies, setProxies] = useState<ProxyProfile[]>([]);
  const [showForm, setShowForm] = useState(false);
  // A cTrader card's Reconnect opens the same form for a new pair (50.2).
  const [editing, setEditing] = useState<OcdAccount | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setAccounts(await accountsApi.list(baseUrl));
    } catch (error) {
      toast.error("Accounts", messageOf(error));
      setAccounts([]);
    }
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    // The route editor lists the owner's profiles; without any it still offers
    // global and direct (66.5).
    void listProxies(baseUrl)
      .then((next) => {
        if (!cancelled) setProxies(next);
      })
      .catch(() => {
        if (!cancelled) setProxies([]);
      });
    void accountsApi
      .list(baseUrl)
      .then((next) => {
        if (!cancelled) setAccounts(next);
      })
      .catch((error) => {
        if (cancelled) return;
        toast.error("Accounts", messageOf(error));
        setAccounts([]);
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  async function remove(id: string) {
    try {
      await accountsApi.remove(baseUrl, id);
      setConfirming(null);
      await load();
    } catch (error) {
      toast.error("Delete failed", messageOf(error));
    }
  }

  async function enable(account: OcdAccount) {
    try {
      await accountsApi.patch(baseUrl, account.id, {
        tradingEnabled: !account.tradingEnabled,
        // Live is the one mode the server wants acknowledged explicitly.
        confirmLive: account.mode === "live",
      });
      setConfirming(null);
      await load();
    } catch (error) {
      toast.error("Account update failed", messageOf(error));
    }
  }

  async function test(account: OcdAccount) {
    try {
      const result = await accountsApi.test(baseUrl, account.id);
      if (result.ok) {
        const logins = (result.accounts ?? []).map((trader) => trader.traderLogin).join(", ");
        toast.success(account.label, logins ? `Accounts: ${logins}` : "Connection works");
      } else {
        toast.error(account.label, result.error ?? "Connection failed");
      }
      await load();
    } catch (error) {
      toast.error(account.label, messageOf(error));
    }
  }

  return (
    <div className="space-y-3">
      <p className="text-[11px] text-muted-foreground">
        {"Plain-text ws:// gateway accounts use OCD_GATEWAY_PLAIN_NETS; OCD_OPEN_NETS only decides which clients skip the login. wss:// needs neither."}
      </p>
      {accounts === null ? (
        <p className="text-xs text-muted-foreground">Loading…</p>
      ) : accounts.length === 0 ? (
        <p className="text-xs text-muted-foreground">No accounts yet.</p>
      ) : (
        <ul className="space-y-2">
          {accounts.map((account) => (
            <li
              key={account.id}
              data-account-card
              className="space-y-2 rounded-lg border border-border bg-background/30 p-3 text-xs"
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="font-medium">{account.label}</span>
                <span className="text-muted-foreground">
                  {account.platform} · {account.mode}
                </span>
                <span className={account.tradingEnabled ? "text-primary" : "text-muted-foreground"}>
                  {account.tradingEnabled ? "trading on" : "trading off"}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                {account.platform === "ctrader" ? (
                  <>
                    <span className={account.connected ? "text-primary" : "text-amber-500"}>
                      {account.connected
                        ? tokenExpired(account)
                          ? "token expired"
                          : "connected"
                        : "not connected"}
                    </span>
                    {account.environment && <span>· {account.environment}</span>}
                    <span>· login {account.login ?? "not picked"}</span>
                    {account.expiresAt && <span>· expires {shortDate(account.expiresAt)}</span>}
                    {account.lastOk && <span>· last ok {shortDate(account.lastOk)}</span>}
                    {account.credentialSource && <span>· uses the data source credential</span>}
                  </>
                ) : (
                  <span>
                    {account.credentialSource
                      ? "uses the data source credential"
                      : account.hasSecret
                        ? "credential saved"
                        : "no credential"}
                  </span>
                )}
              </div>
              {account.proxyName && (
                <div className="mt-0.5 text-[11px] text-muted-foreground">
                  route: {account.proxyName}
                  {account.fallbackDirect ? " · fallback direct" : ""}
                </div>
              )}
              {account.status !== "finished" && (
                <RouteEditor
                  key={`${account.id}:${account.proxyId ?? ""}:${account.fallbackDirect}`}
                  baseUrl={baseUrl}
                  account={account}
                  proxies={proxies}
                  onSaved={load}
                />
              )}
              <div className="mt-1 flex flex-wrap gap-1">
                <Button size="sm" variant="outline" onClick={() => void test(account)}>
                  Test
                </Button>
                {account.platform === "ctrader" && (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      setEditing(account);
                      setShowForm(true);
                    }}
                  >
                    Reconnect
                  </Button>
                )}
                <Button
                  size="sm"
                  variant={account.tradingEnabled ? "secondary" : "success"}
                  onClick={() =>
                    confirming === `enable:${account.id}`
                      ? void enable(account)
                      : setConfirming(`enable:${account.id}`)
                  }
                >
                  {confirming === `enable:${account.id}`
                    ? "Confirm enable"
                    : account.tradingEnabled
                      ? "Disable trading"
                      : "Enable trading"}
                </Button>
                <Button
                  size="sm"
                  variant="destructive"
                  onClick={() =>
                    confirming === `delete:${account.id}`
                      ? void remove(account.id)
                      : setConfirming(`delete:${account.id}`)
                  }
                >
                  {confirming === `delete:${account.id}` ? "Confirm delete" : "Delete"}
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {showForm ? (
        <NewAccountForm
          baseUrl={baseUrl}
          account={editing}
          onSaved={async () => {
            setShowForm(false);
            setEditing(null);
            await load();
          }}
          onCancel={() => {
            setShowForm(false);
            setEditing(null);
          }}
        />
      ) : (
        <Button size="sm" onClick={() => setShowForm(true)}>
          Add account
        </Button>
      )}
    </div>
  );
}

/** Unix seconds → `2026-12-10`, the form the card shows. */
function shortDate(seconds: number): string {
  return new Date(seconds * 1000).toISOString().slice(0, 10);
}

/** A store token that is about to stop working says so on the card. */
function tokenExpired(account: OcdAccount): boolean {
  return account.expiresAt !== undefined && account.expiresAt * 1000 < Date.now();
}

function emptyCtrader(environment: "demo" | "live"): CtraderFields {
  return {
    client_id: "",
    client_secret: "",
    access_token: "",
    refresh_token: "",
    environment,
    login: "",
  };
}

const fieldClass =
  "w-full rounded-md border border-border bg-background px-2 py-1 text-xs";

function NewAccountForm({
  baseUrl,
  account,
  onSaved,
  onCancel,
}: {
  baseUrl: string;
  /** A card's Reconnect: same form, new pair (50.2). */
  account?: OcdAccount | null;
  onSaved: () => Promise<void>;
  onCancel: () => void;
}) {
  const [label, setLabel] = useState(account?.label ?? "");
  const [platform, setPlatform] = useState<string>(account?.platform ?? PLATFORMS[0]);
  const [mode, setMode] = useState<OcdAccount["mode"]>(account?.mode ?? "demo");
  const [credential, setCredential] = useState("");
  const [ctrader, setCtrader] = useState<CtraderFields>(() =>
    emptyCtrader(account?.environment === "live" ? "live" : "demo"),
  );
  const [sources, setSources] = useState<Source[]>([]);
  const [linkedSource, setLinkedSource] = useState<Source | null>(null);
  // A test needs a stored account: the first one creates a draft that Save
  // promotes and Cancel deletes, so testing never leaves a stray row.
  const [draftId, setDraftId] = useState<string | null>(null);
  const draftRef = useRef<string | null>(null);
  const unmountedRef = useRef(false);
  const [traders, setTraders] = useState<TraderAccount[] | null>(null);
  const [redirectUri, setRedirectUri] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const isCtrader = platform === "ctrader";
  const environment = ctrader.environment;
  const ctraderSources = sources.filter(
    (source) =>
      source.kind === "ctrader" &&
      source.enabled &&
      source.hasSecret &&
      source.status === "ok",
  );
  const availableSource =
    ctraderSources.find((source) => source.environment === environment) ?? null;

  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      const orphan = draftRef.current;
      draftRef.current = null;
      if (orphan) void accountsApi.remove(baseUrl, orphan).catch(() => {});
    };
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    void listSources(baseUrl || undefined).then(
      (rows) => {
        if (!cancelled) setSources(rows);
      },
      () => {
        if (!cancelled) setSources([]);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  /** The credential as the server wants it, or `undefined` for "no change". */
  function typedCredential(): CtraderFields | string | undefined {
    if (!isCtrader) return credential || undefined;
    if (linkedSource) return undefined;
    if (!ctrader.client_id.trim()) return undefined;
    return {
      ...ctrader,
      client_id: ctrader.client_id.trim(),
      login: ctrader.login?.trim() || undefined,
    };
  }

  async function testPair() {
    setBusy(true);
    setError("");
    try {
      let id = account?.id ?? draftRef.current;
      if (!id) {
        const created = await accountsApi.create(baseUrl, {
          label: label.trim() || platform,
          platform,
          mode: environment,
          ...(linkedSource
            ? { credentialSource: linkedSource.id }
            : { credential: { ...ctrader, login: ctrader.login?.trim() || undefined } }),
          ...(ctrader.login?.trim() ? { login: ctrader.login.trim() } : {}),
        });
        if (unmountedRef.current) {
          void accountsApi.remove(baseUrl, created.id).catch(() => {});
          return;
        }
        id = created.id;
        draftRef.current = id;
        setDraftId(id);
      }
      const result = await accountsApi.test(baseUrl, id);
      if (unmountedRef.current) return;
      if (!result.ok) {
        setError(result.error ?? "cTrader refused the credentials");
        return;
      }
      const list = result.accounts ?? [];
      setTraders(list);
      if (!ctrader.login && list[0]) {
        setCtrader((current) => ({ ...current, login: String(list[0]?.traderLogin) }));
      }
    } catch (problem) {
      if (!unmountedRef.current) setError(messageOf(problem));
    } finally {
      if (!unmountedRef.current) setBusy(false);
    }
  }

  async function connect() {
    if (!account) return;
    setError("");
    try {
      const started = await oauthApi.start(baseUrl, account.id);
      setRedirectUri(started.redirectUri);
      window.open(started.url, "_blank", "noopener,noreferrer");
    } catch (problem) {
      setError(messageOf(problem));
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError("");
    try {
      const picked = ctrader.login?.trim() || undefined;
      const replacement = typedCredential();
      if (account) {
        await accountsApi.patch(baseUrl, account.id, {
          label: label.trim(),
          mode: isCtrader ? environment : mode,
          ...(replacement ? { credential: replacement } : {}),
          ...(isCtrader && picked ? { login: picked } : {}),
        });
      } else if (draftId) {
        await accountsApi.patch(baseUrl, draftId, {
          label: label.trim(),
          ...(isCtrader && picked ? { login: picked } : {}),
        });
        draftRef.current = null;
        setDraftId(null);
      } else {
        await accountsApi.create(baseUrl, {
          label: label.trim(),
          platform,
          mode: isCtrader ? environment : mode,
          ...(linkedSource
            ? { credentialSource: linkedSource.id }
            : { credential: replacement }),
          ...(isCtrader && picked ? { login: picked } : {}),
        });
      }
      setCredential("");
      setCtrader(emptyCtrader(environment));
      setLinkedSource(null);
      toast.success("Account saved", label.trim());
      await onSaved();
    } catch (problem) {
      toast.error("Account not saved", messageOf(problem));
    } finally {
      setBusy(false);
    }
  }

  async function cancel() {
    const orphan = draftRef.current;
    draftRef.current = null;
    setDraftId(null);
    if (orphan) {
      try {
        await accountsApi.remove(baseUrl, orphan);
      } catch {
        // A draft the server already dropped is not an error to the owner.
      }
    }
    setLinkedSource(null);
    onCancel();
  }

  return (
    <form onSubmit={submit} className="space-y-2 rounded-md border border-border/60 p-2">
      <label className="block text-xs font-medium" htmlFor="account-label">
        Label
      </label>
      <input
        id="account-label"
        value={label}
        onChange={(event) => setLabel(event.target.value)}
        className={fieldClass}
      />
      <div className="flex gap-2">
        <div className="flex-1">
          <label className="block text-xs font-medium" htmlFor="account-platform">
            Platform
          </label>
          <select
            id="account-platform"
            value={platform}
            onChange={(event) => setPlatform(event.target.value)}
            disabled={Boolean(account)}
            className={fieldClass}
          >
            {PLATFORMS.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
        </div>
        <div className="flex-1">
          <label className="block text-xs font-medium" htmlFor="account-mode">
            {isCtrader ? "Environment" : "Mode"}
          </label>
          {isCtrader ? (
            <select
              id="account-mode"
              value={environment}
              onChange={(event) =>
                setCtrader({ ...ctrader, environment: event.target.value as "demo" | "live" })
              }
              className={fieldClass}
            >
              <option value="demo">demo</option>
              <option value="live">live</option>
            </select>
          ) : (
            <select
              id="account-mode"
              value={mode}
              onChange={(event) => setMode(event.target.value as OcdAccount["mode"])}
              className={fieldClass}
            >
              {MODES.map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </select>
          )}
        </div>
      </div>

      {isCtrader && !account && availableSource && !linkedSource && (
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => {
            setLinkedSource(availableSource);
            setCtrader({ ...emptyCtrader(availableSource.environment as "demo" | "live"), login: "" });
            setTraders(null);
            setError("");
          }}
        >
          Use the cTrader data source
        </Button>
      )}
      {isCtrader && linkedSource && (
        <p className="rounded border border-border/60 bg-secondary/20 px-2 py-1 text-[11px] text-muted-foreground">
          Uses the {linkedSource.label} data source credential
        </p>
      )}

      {isCtrader ? (
        <>
          {!linkedSource &&
            (
              [
                ["client_id", "Client ID", "text"],
                ["client_secret", "Secret", "password"],
                ["access_token", "Access token", "password"],
                ["refresh_token", "Refresh token", "password"],
              ] as const
            ).map(([key, title, type]) => (
            <label key={key} className="block text-xs font-medium" htmlFor={`ctrader-${key}`}>
              {title}
              <input
                id={`ctrader-${key}`}
                type={type}
                autoComplete="new-password"
                value={ctrader[key] ?? ""}
                onChange={(event) => setCtrader({ ...ctrader, [key]: event.target.value })}
                className={fieldClass}
              />
            </label>
          ))}
          {account && (
            <div className="space-y-1 rounded border border-border/60 bg-secondary/20 p-1.5">
              <Button type="button" size="sm" onClick={() => void connect()}>
                Connect with cTrader
              </Button>
              <p className="text-[10px] text-muted-foreground">
                {redirectUri
                  ? `Add this redirect URI at openapi.ctrader.com: ${redirectUri}`
                  : "Opens cTrader; the redirect URI must be registered there first."}
              </p>
            </div>
          )}
          <div className="flex items-center gap-2">
            <Button type="button" size="sm" variant="outline" onClick={() => void testPair()}>
              Test
            </Button>
            <span className="text-[11px] text-muted-foreground">
              {traders
                ? `${traders.length} account${traders.length === 1 ? "" : "s"} visible`
                : "The token is stored first, then checked"}
            </span>
          </div>
          {traders && traders.length > 0 && (
            <div className="space-y-1">
              <p className="text-[11px] text-muted-foreground">Pick the trading account</p>
              {traders.map((trader) => (
                <label key={trader.ctidTraderAccountId} className="flex items-center gap-1.5 text-xs">
                  <input
                    type="radio"
                    name="ctrader-login"
                    checked={ctrader.login === String(trader.traderLogin)}
                    onChange={() =>
                      setCtrader({ ...ctrader, login: String(trader.traderLogin) })
                    }
                  />
                  <span>
                    {trader.traderLogin} · {trader.brokerTitleShort} ·{" "}
                    {trader.isLive ? "live" : "demo"}
                  </span>
                </label>
              ))}
            </div>
          )}
          {error && <p className="text-[11px] text-red-500">{error}</p>}
        </>
      ) : (
        <>
          <label className="block text-xs font-medium" htmlFor="account-password">
            Password
          </label>
          <input
            id="account-password"
            type="password"
            autoComplete="new-password"
            value={credential}
            onChange={(event) => setCredential(event.target.value)}
            className={fieldClass}
          />
        </>
      )}

      <div className="flex justify-end gap-2">
        <Button type="button" size="sm" variant="ghost" onClick={() => void cancel()}>
          Cancel
        </Button>
        <Button
          type="submit"
          size="sm"
          loading={busy}
          disabled={
            label.trim().length === 0 ||
            (isCtrader && !account && !draftId && !linkedSource && !typedCredential())
          }
        >
          {account ? "Replace key" : "Save account"}
        </Button>
      </div>
    </form>
  );
}

async function copy(text: string) {
  // `navigator.clipboard` is undefined on the plain-HTTP LAN origin the box
  // serves, so fall back to a selection + execCommand.
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    } else {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.append(area);
      area.select();
      const copied = document.execCommand("copy");
      area.remove();
      if (!copied) throw new Error("execCommand refused");
    }
    toast.success("Copied", "Paste it where it belongs");
  } catch {
    toast.error("Copy failed", "Select the text and copy it");
  }
}

export function TokensTab({ baseUrl, unlocked }: { baseUrl: string; unlocked: boolean }) {
  const [tokens, setTokens] = useState<OcdToken[] | null>(null);
  const [minted, setMinted] = useState<string | null>(null);
  const [showForm, setShowForm] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setTokens(await tokensApi.list(baseUrl));
    } catch (error) {
      toast.error("API tokens", messageOf(error));
      setTokens([]);
    }
  }, [baseUrl]);

  useEffect(() => {
    let cancelled = false;
    void tokensApi
      .list(baseUrl)
      .then((next) => {
        if (!cancelled) setTokens(next);
      })
      .catch((error) => {
        if (cancelled) return;
        toast.error("API tokens", messageOf(error));
        setTokens([]);
      });
    return () => {
      cancelled = true;
    };
  }, [baseUrl]);

  const [asking, setAsking] = useState<{
    token: OcdToken;
    accountId: string;
    enabled: boolean;
  } | null>(null);

  async function toggleUiMoney(
    token: OcdToken,
    mode: { accountId: string; mode: string; uiMoney: boolean },
  ) {
    try {
      await agentsApi.setUiMoney(baseUrl, token.id, {
        accountId: mode.accountId,
        enabled: !mode.uiMoney,
      });
      await load();
    } catch (error) {
      // A live account needs the typed name and the PIN, in this dialog.
      if (codeOf(error) === "pin_required" || codeOf(error) === "account_name") {
        setAsking({ token, accountId: mode.accountId, enabled: !mode.uiMoney });
        return;
      }
      toast.error("Agent permission", messageOf(error));
    }
  }

  async function confirmUiMoney(event: FormEvent) {
    event.preventDefault();
    if (!asking) return;
    const form = new FormData(event.currentTarget as HTMLFormElement);
    try {
      await agentsApi.setUiMoney(baseUrl, asking.token.id, {
        accountId: asking.accountId,
        enabled: asking.enabled,
        accountName: String(form.get("accountName") ?? ""),
        pin: String(form.get("pin") ?? ""),
      });
      setAsking(null);
      await load();
    } catch (error) {
      toast.error("Agent permission", pinErrorText(error));
    }
  }

  async function revoke(id: string) {
    try {
      await tokensApi.revoke(baseUrl, id);
      await load();
    } catch (error) {
      toast.error("Revoke failed", messageOf(error));
    }
  }

  async function stopAll() {
    try {
      await agentsApi.stopAll(baseUrl);
      toast.warning("Agents stopped", "Every agent and server script stopped");
      await load();
    } catch (error) {
      toast.error("Stop agents failed", messageOf(error));
    }
  }

  const mcpUrl = `${(baseUrl || window.location.origin).replace(/\/$/, "")}/mcp`;
  const snippets = harnessSnippets(mcpUrl);

  return (
    <div className="space-y-3 text-xs">
      <div className="flex items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/5 p-2">
        <div>
          <p className="font-medium">Stop all agents</p>
          <p className="text-muted-foreground">
            Pause every agent and server script and clear in-flight keys.
          </p>
        </div>
        <Button size="sm" variant="destructive" onClick={() => void stopAll()}>
          Stop all agents
        </Button>
      </div>
      <div className="space-y-1 rounded-md border border-border/60 p-2">
        <div className="flex items-center justify-between gap-2">
          <p className="font-medium">MCP connection</p>
          <Button size="sm" variant="outline" onClick={() => void copy(mcpUrl)}>
            Copy URL
          </Button>
        </div>
        <code className="block break-all font-mono text-[11px] select-all">{mcpUrl}</code>
        <details>
          <summary className="cursor-pointer text-muted-foreground">Client snippets</summary>
          <div className="mt-1 space-y-1">
            {snippets.map((snippet) => (
              <div key={snippet.id} className="space-y-0.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-muted-foreground">{snippet.label}</span>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => void copy(snippet.text)}
                  >
                    Copy
                  </Button>
                </div>
                <pre className="overflow-x-auto rounded-md border border-border/60 bg-muted/40 p-2 font-mono text-[11px]">
                  {snippet.text}
                </pre>
                <p className="text-muted-foreground">{snippet.note}</p>
              </div>
            ))}
          </div>
        </details>
        <p className="text-muted-foreground">
          The token replaces <code>&lt;token&gt;</code> and is shown once, when you create it.
          A remote connector in Claude Desktop needs a public host; this URL works from
          this machine or the LAN.
        </p>
        <p className="text-muted-foreground">{HARNESS_TLS_NOTE}</p>
      </div>
      {minted && (
        <div className="space-y-1 rounded-md border border-primary/40 bg-primary/5 p-2">
          <p className="font-medium">Copy this token now — it is not shown again.</p>
          <code className="block break-all font-mono">{minted}</code>
          <Button size="sm" variant="outline" onClick={() => setMinted(null)}>
            Done
          </Button>
        </div>
      )}
      {tokens === null ? (
        <p className="text-muted-foreground">Loading…</p>
      ) : tokens.length === 0 ? (
        <p className="text-muted-foreground">No agents yet.</p>
      ) : (
        <ul className="space-y-2">
          {tokens.map((token) => {
            const last = token.recentCalls[0];
            return (
            <li
              key={token.id}
              className="flex flex-wrap items-center gap-1.5 rounded-lg border border-border bg-background/30 p-3"
            >
              <span className="font-medium">{token.label}</span>
              <span className="rounded bg-muted px-1 text-muted-foreground">{token.kind}</span>
              <code className="text-muted-foreground">{token.prefix}…</code>
              <span className="text-muted-foreground">{token.scopes.join(", ")}</span>
              <span className="text-muted-foreground">
                {token.allowedAccounts.length === 0
                  ? "all accounts"
                  : token.allowedAccounts.join(", ")}
              </span>
              <span className="text-muted-foreground">
                {token.dailyQuota > 0
                  ? `${token.callsToday} / ${token.dailyQuota} calls today`
                  : `${token.callsToday} calls today`}
              </span>
              {token.dailyQuota > 0 && (
                <span className="text-muted-foreground">
                  {Math.min(100, Math.round((token.callsToday / token.dailyQuota) * 100))}% used
                </span>
              )}
              {token.rateLimitPerMinute > 0 && (
                <span className="text-muted-foreground">{token.rateLimitPerMinute}/min</span>
              )}
              {token.scopes.includes("trade") && (
                <span className="text-muted-foreground">
                  max {token.maxLots ?? 0} lots · {token.symbols.join(", ")}
                </span>
              )}
              {token.modes?.length > 0 && (
                <span className="flex flex-wrap items-center gap-1 text-muted-foreground">
                  {token.modes.map((mode) => (
                    <button
                      key={mode.accountId}
                      type="button"
                      title="Allow or stop money commands through the terminal UI"
                      className="rounded border border-border/60 px-1 hover:bg-muted"
                      onClick={() => void toggleUiMoney(token, mode)}
                    >
                      {mode.accountId}: {mode.mode}
                      {mode.uiMoney ? " · ui money on" : ""}
                    </button>
                  ))}
                </span>
              )}
              {last && (
                <span
                  className="text-muted-foreground"
                  title={new Date(last.ts * 1000).toISOString()}
                >
                  last: {last.tool} ({last.result})
                </span>
              )}
              <Button
                size="sm"
                variant="destructive"
                onClick={() =>
                  confirming === token.id
                    ? void revoke(token.id)
                    : setConfirming(token.id)
                }
              >
                {confirming === token.id ? "Confirm revoke" : "Revoke"}
              </Button>
            </li>
            );
          })}
        </ul>
      )}
      {asking && (
        <form
          onSubmit={confirmUiMoney}
          className="space-y-1 rounded-md border border-border/60 p-2"
        >
          <p className="font-medium">
            Allow money commands on {asking.accountId}?
          </p>
          <p className="text-muted-foreground">
            A live account needs its exact name and the trading PIN.
          </p>
          <div className="flex gap-2">
            <input
              name="accountName"
              aria-label="Account name"
              placeholder="Account name"
              className="flex-1 rounded-md border border-border bg-background px-2 py-1"
            />
            <input
              name="pin"
              aria-label="PIN"
              type="password"
              inputMode="numeric"
              placeholder="PIN"
              className="w-24 rounded-md border border-border bg-background px-2 py-1"
            />
          </div>
          <div className="flex gap-2">
            <Button type="submit" size="sm">
              Enable
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => setAsking(null)}>
              Cancel
            </Button>
          </div>
        </form>
      )}
      {showForm ? (
        <NewTokenForm
          baseUrl={baseUrl}
          onMinted={async (token) => {
            setMinted(token);
            setShowForm(false);
            await load();
          }}
          onCancel={() => setShowForm(false)}
        />
      ) : (
        <Button
          size="sm"
          onClick={() => setShowForm(true)}
          disabled={!unlocked}
          title={unlocked ? undefined : "Unlock trading first"}
        >
          Create token
        </Button>
      )}
    </div>
  );
}

function NewTokenForm({
  baseUrl,
  onMinted,
  onCancel,
}: {
  baseUrl: string;
  onMinted: (token: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [label, setLabel] = useState("");
  const [scopes, setScopes] = useState<string[]>(["read"]);
  const [maxLots, setMaxLots] = useState("0.1");
  const [symbols, setSymbols] = useState("EURUSD");
  const [kind, setKind] = useState("assistant");
  const [accounts, setAccounts] = useState("");
  const [rateLimit, setRateLimit] = useState("0");
  const [dailyQuota, setDailyQuota] = useState("0");
  const [mode, setMode] = useState("none");
  const [maxOpenLots, setMaxOpenLots] = useState("");
  const [maxLossPerDay, setMaxLossPerDay] = useState("");
  const [maxOrdersPerHour, setMaxOrdersPerHour] = useState("");
  const [busy, setBusy] = useState(false);

  function toggle(scope: string) {
    setScopes((held) =>
      held.includes(scope) ? held.filter((name) => name !== scope) : [...held, scope],
    );
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    try {
      const result = await tokensApi.create(baseUrl, {
        label: label.trim(),
        scopes,
        maxLots: scopes.includes("trade") ? Number(maxLots) : undefined,
        symbols: scopes.includes("trade")
          ? symbols.split(",").map((symbol) => symbol.trim()).filter(Boolean)
          : undefined,
        kind,
        allowedAccounts: accounts
          .split(",")
          .map((account) => account.trim())
          .filter(Boolean),
        rateLimitPerMinute: Number(rateLimit) || 0,
        dailyQuota: Number(dailyQuota) || 0,
        mode: scopes.includes("trade") ? mode : undefined,
        maxOpenLots: maxOpenLots === "" ? undefined : Number(maxOpenLots),
        maxLossPerDay: maxLossPerDay === "" ? undefined : Number(maxLossPerDay),
        maxOrdersPerHour: maxOrdersPerHour === "" ? undefined : Number(maxOrdersPerHour),
      });
      await onMinted(result.token);
    } catch (error) {
      toast.error("Token not created", messageOf(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form onSubmit={submit} className="space-y-2 rounded-md border border-border/60 p-2">
      <label className="block font-medium" htmlFor="token-label">
        Label
      </label>
      <input
        id="token-label"
        value={label}
        onChange={(event) => setLabel(event.target.value)}
        className="w-full rounded-md border border-border bg-background px-2 py-1"
      />
      <div className="flex gap-2">
        <div className="w-32">
          <label className="block font-medium" htmlFor="agent-kind">
            Kind
          </label>
          <select
            id="agent-kind"
            value={kind}
            onChange={(event) => setKind(event.target.value)}
            className="w-full rounded-md border border-border bg-background px-2 py-1"
          >
            <option value="assistant">assistant</option>
            <option value="strategy">strategy</option>
            <option value="script">script</option>
          </select>
        </div>
        <div className="flex-1">
          <label className="block font-medium" htmlFor="agent-accounts">
            Allowed accounts
          </label>
          <input
            id="agent-accounts"
            value={accounts}
            placeholder="empty means every account"
            onChange={(event) => setAccounts(event.target.value)}
            className="w-full rounded-md border border-border bg-background px-2 py-1"
          />
        </div>
      </div>
      <div className="flex gap-2">
        <div className="w-32">
          <label className="block font-medium" htmlFor="agent-rate">
            Calls / minute
          </label>
          <input
            id="agent-rate"
            type="number"
            min="0"
            value={rateLimit}
            onChange={(event) => setRateLimit(event.target.value)}
            className="w-full rounded-md border border-border bg-background px-2 py-1"
          />
        </div>
        <div className="w-32">
          <label className="block font-medium" htmlFor="agent-quota">
            Daily quota
          </label>
          <input
            id="agent-quota"
            type="number"
            min="0"
            value={dailyQuota}
            onChange={(event) => setDailyQuota(event.target.value)}
            className="w-full rounded-md border border-border bg-background px-2 py-1"
          />
        </div>
        <p className="flex-1 self-end text-muted-foreground">0 means no limit.</p>
      </div>
      <fieldset className="space-y-1">
        <legend className="font-medium">Scopes</legend>
        {["read", "journal", "trade", "admin", "spend"].map((scope) => (
          <label key={scope} className="mr-3 inline-flex items-center gap-1">
            <input
              type="checkbox"
              checked={scopes.includes(scope)}
              onChange={() => toggle(scope)}
            />
            {scope}
          </label>
        ))}
      </fieldset>
      {scopes.includes("trade") && (
        <div className="flex gap-2">
          <div className="w-20">
            <label className="block font-medium" htmlFor="token-lots">
              Max lots
            </label>
            <input
              id="token-lots"
              type="number"
              step="0.01"
              min="0.01"
              value={maxLots}
              onChange={(event) => setMaxLots(event.target.value)}
              className="w-full rounded-md border border-border bg-background px-2 py-1"
            />
          </div>
          <div className="flex-1">
            <label className="block font-medium" htmlFor="token-symbols">
              Symbols
            </label>
            <input
              id="token-symbols"
              value={symbols}
              onChange={(event) => setSymbols(event.target.value)}
              className="w-full rounded-md border border-border bg-background px-2 py-1"
            />
          </div>
        </div>
      )}
      {scopes.includes("trade") && (
        <div className="space-y-1">
          <div className="flex gap-2">
            <div className="w-28">
              <label className="block font-medium" htmlFor="token-mode">
                Mode
              </label>
              <select
                id="token-mode"
                value={mode}
                onChange={(event) => setMode(event.target.value)}
                className="w-full rounded-md border border-border bg-background px-2 py-1"
              >
                <option value="none">none (off)</option>
                <option value="propose">propose</option>
                <option value="confirm">confirm</option>
                <option value="auto">auto (simulated only)</option>
              </select>
            </div>
            <div className="w-28">
              <label className="block font-medium" htmlFor="token-open-lots">
                Max open lots
              </label>
              <input
                id="token-open-lots"
                type="number"
                step="0.01"
                min="0"
                value={maxOpenLots}
                onChange={(event) => setMaxOpenLots(event.target.value)}
                className="w-full rounded-md border border-border bg-background px-2 py-1"
              />
            </div>
            <div className="w-28">
              <label className="block font-medium" htmlFor="token-loss">
                Max loss / day
              </label>
              <input
                id="token-loss"
                type="number"
                step="0.01"
                min="0"
                value={maxLossPerDay}
                onChange={(event) => setMaxLossPerDay(event.target.value)}
                className="w-full rounded-md border border-border bg-background px-2 py-1"
              />
            </div>
            <div className="w-28">
              <label className="block font-medium" htmlFor="token-orders">
                Orders / hour
              </label>
              <input
                id="token-orders"
                type="number"
                min="0"
                value={maxOrdersPerHour}
                onChange={(event) => setMaxOrdersPerHour(event.target.value)}
                className="w-full rounded-md border border-border bg-background px-2 py-1"
              />
            </div>
          </div>
          <p className="text-muted-foreground">
            Blank caps mean none. A mode applies to every allowed account, so name them
            explicitly.
          </p>
        </div>
      )}
      <div className="flex justify-end gap-2">
        <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" loading={busy} disabled={label.trim().length === 0}>
          Create token
        </Button>
      </div>
    </form>
  );
}

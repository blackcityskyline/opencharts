/* eslint-disable react-refresh/only-export-components */
import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { Lock, LockOpen, OctagonX, Settings } from "lucide-react";
import { Button } from "@/components/ui/button";
import { refreshAuth, useOcdAuth, type OcdAuth } from "./auth.ts";
import { OpenNetworkNotice } from "./OpenNetwork.tsx";
import { toast } from "@/services/toast.ts";
import { tradingApi, ApiFailure, codeOf, type TradingState } from "./trading";

export const TRADING_STATE_EVENT = "ocd-trading-state-changed";

type TradingLockVariant = "full" | "panel" | "topbar";

export function TradingLockControl({
  baseUrl,
  variant,
  onOpenSettings,
}: {
  baseUrl?: string;
  variant: TradingLockVariant;
  onOpenSettings?: () => void;
}) {
  if (import.meta.env.VITE_OCD !== "1") return null;
  return (
    <LockControl
      baseUrl={baseUrl ?? import.meta.env.VITE_OCD_URL?.trim() ?? ""}
      variant={variant}
      onOpenSettings={onOpenSettings}
    />
  );
}

function LockControl({
  baseUrl,
  variant,
  onOpenSettings,
}: {
  baseUrl: string;
  variant: TradingLockVariant;
  onOpenSettings?: () => void;
}) {
  const [state, setState] = useState<TradingState | null>(null);
  const [dialog, setDialog] = useState<"unlock" | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const auth = useOcdAuth();

  const refresh = useCallback(async () => {
    try {
      setState(await tradingApi.state(baseUrl));
    } catch {
      // Keep the last known state through a transient failure.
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
    void refreshAuth(baseUrl);
  }, [baseUrl]);

  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void refresh();
    }, 2_500);
    window.addEventListener("focus", onVisible);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onVisible);
      document.removeEventListener("visibilitychange", onVisible);
    };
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

  if (!state) return null;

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

  const icon = state.killSwitch ? (
    <OctagonX className="icon-md" />
  ) : state.unlocked ? (
    <LockOpen className="icon-md" />
  ) : (
    <Lock className="icon-md" />
  );

  const menu = (
    <div
      role="menu"
      aria-label="Trading lock"
      className={`absolute top-full z-[100] mt-1 w-40 rounded-panel border border-outline bg-card py-1 text-xs shadow-xl ${
        variant === "panel" ? "left-0" : "right-0"
      }`}
    >
      <button
        type="button"
        role="menuitem"
        onClick={() => void lockNow()}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-foreground hover:bg-secondary"
      >
        <Lock className="icon-sm" />
        Lock now
      </button>
      <button
        type="button"
        role="menuitem"
        onClick={() => void kill()}
        className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-destructive hover:bg-destructive/15"
      >
        <OctagonX className="icon-sm" />
        Kill switch
      </button>
      {state.killSwitch && (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            setMenuOpen(false);
            setDialog("unlock");
          }}
          className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-foreground hover:bg-secondary"
        >
          <LockOpen className="icon-sm" />
          Unlock with PIN
        </button>
      )}
    </div>
  );

  const unlockDialog = dialog === "unlock" && (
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
  );

  if (variant === "panel") {
    return (
      <div ref={containerRef} className="relative flex shrink-0 items-center">
        <button
          type="button"
          aria-label={label}
          title={label}
          aria-haspopup={state.killSwitch || state.unlocked ? "menu" : "dialog"}
          aria-expanded={menuOpen}
          data-glyph={glyph}
          onClick={() => {
            if (!state.killSwitch && !state.unlocked) {
              setMenuOpen(false);
              setDialog("unlock");
            } else setMenuOpen((open) => !open);
          }}
          className={`flex items-center rounded-control p-1 hover:bg-secondary ${tone}`}
        >
          {icon}
        </button>
        {menuOpen && (state.killSwitch || state.unlocked) && menu}
        {unlockDialog}
      </div>
    );
  }

  if (variant === "topbar") {
    return (
      <div ref={containerRef} className="relative z-[110] flex shrink-0 items-center gap-0.5">
        {state.killSwitch && (
          <button
            type="button"
            aria-label="Kill switch on"
            title="Kill switch on"
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            data-glyph="octagon-x"
            onClick={() => setMenuOpen((open) => !open)}
            className="rounded-control p-1.5 text-destructive hover:bg-secondary"
          >
            <OctagonX className="icon-md" />
          </button>
        )}
        {menuOpen && state.killSwitch && menu}
        {unlockDialog}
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
        className={`flex items-center gap-1 rounded-control px-1.5 py-1.5 hover:bg-secondary ${tone}`}
      >
        {icon}
      </button>
      <button
        type="button"
        aria-label="Kill switch"
        title="Kill switch: stop every trade now"
        onClick={() => void kill()}
        className="rounded-control p-1.5 text-muted-foreground hover:bg-destructive/15 hover:text-destructive"
      >
        <OctagonX className="icon-md" />
      </button>
      {onOpenSettings && (
        <button
          type="button"
          aria-label="Trading settings"
          title="Access and trading accounts"
          onClick={onOpenSettings}
          className="rounded-control p-1.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
        >
          <Settings className="icon-md" />
        </button>
      )}
      {unlockDialog}
    </div>
  );
}

export function messageOf(error: unknown): string {
  // The open-network notice with its button is the one presentation of this
  // refusal; callers must not also print the raw server text.
  if (codeOf(error) === "session_required") return "";
  return error instanceof Error ? error.message : "Request failed";
}

/** A wrong PIN is a refusal inside the dialog, not a lost session. */
export function pinErrorText(error: unknown): string {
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

export function PinPrompt({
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
            className="w-full rounded-control border border-outline bg-background px-2 py-1.5 font-mono text-base tracking-widest"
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
                className="w-full rounded-control border border-outline bg-background px-2 py-1.5 font-mono text-base tracking-widest"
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

export function UnlockDialog({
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
        className="w-full max-w-md space-y-3 rounded-panel border border-outline bg-card p-4 text-sm shadow-2xl"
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


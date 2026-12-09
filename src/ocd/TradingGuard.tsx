import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { Lock, LockOpen, OctagonX, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import { toast } from "@/services/toast.ts";
import {
  accountsApi,
  tokensApi,
  tradingApi,
  type OcdAccount,
  type OcdToken,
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

export function TradingGuard({ baseUrl }: { baseUrl?: string }) {
  if (import.meta.env.VITE_OCD !== "1") return null;
  return <Guard baseUrl={baseUrl ?? import.meta.env.VITE_OCD_URL?.trim() ?? ""} />;
}

function Guard({ baseUrl }: { baseUrl: string }) {
  const [state, setState] = useState<TradingState | null>(null);
  const [dialog, setDialog] = useState<"unlock" | "settings" | null>(null);

  const refresh = useCallback(async () => {
    try {
      setState(await tradingApi.state(baseUrl));
    } catch {
      // The API is unreachable: say nothing rather than show a false lock.
      setState(null);
    }
  }, [baseUrl]);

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

  if (!state) return null;

  const label = state.killSwitch
    ? "Kill switch on"
    : state.unlocked
      ? "Trading unlocked"
      : "Trading locked";

  async function kill() {
    try {
      await tradingApi.kill(baseUrl);
      toast.warning("Kill switch", "Trading stopped for every account");
      await refresh();
    } catch (error) {
      toast.error("Kill switch failed", messageOf(error));
    }
  }

  return (
    <div className="relative flex shrink-0 items-center gap-0.5">
      <button
        type="button"
        aria-label={label}
        title={label}
        onClick={() => setDialog(dialog === "unlock" ? null : "unlock")}
        className={
          state.killSwitch
            ? "flex items-center gap-1 rounded-md px-1.5 py-1.5 text-destructive hover:bg-secondary"
            : state.unlocked
              ? "flex items-center gap-1 rounded-md px-1.5 py-1.5 text-primary hover:bg-secondary"
              : "flex items-center gap-1 rounded-md px-1.5 py-1.5 text-muted-foreground hover:bg-secondary"
        }
      >
        {state.unlocked ? <LockOpen className="h-4 w-4" /> : <Lock className="h-4 w-4" />}
        <span className="hidden text-[11px] font-medium xl:inline">{label}</span>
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
      <button
        type="button"
        aria-label="Trading settings"
        title="Accounts and API tokens"
        onClick={() => setDialog("settings")}
        className="rounded-md p-1.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
      >
        <Settings className="h-4 w-4" />
      </button>

      {dialog === "unlock" && (
        <UnlockDialog
          baseUrl={baseUrl}
          pinSet={state.pinSet}
          onClose={() => setDialog(null)}
          onDone={async () => {
            setDialog(null);
            await refresh();
          }}
        />
      )}
      {dialog === "settings" && (
        <SettingsDialog
          baseUrl={baseUrl}
          unlocked={state.unlocked}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : "Request failed";
}

function Overlay({ children, onClose }: { children: ReactNode; onClose: () => void }) {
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
        {children}
      </div>
    </div>
  );
}

function UnlockDialog({
  baseUrl,
  pinSet,
  onClose,
  onDone,
}: {
  baseUrl: string;
  pinSet: boolean;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  const [pin, setPin] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    try {
      if (pinSet) {
        await tradingApi.unlock(baseUrl, pin);
        toast.success("Trading unlocked", "It locks again when idle");
      } else {
        await tradingApi.setPin(baseUrl, pin);
        toast.success("PIN saved", "Unlock trading with it");
      }
      setPin("");
      await onDone();
    } catch (error) {
      toast.error(pinSet ? "Unlock failed" : "PIN refused", messageOf(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Overlay onClose={onClose}>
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
      <form onSubmit={submit} className="space-y-2">
        <label className="block text-xs font-medium" htmlFor="trading-pin">
          PIN
        </label>
        <input
          id="trading-pin"
          type="password"
          inputMode="numeric"
          autoComplete="off"
          value={pin}
          onChange={(event) => setPin(event.target.value)}
          className="w-full rounded-md border border-border bg-background px-2 py-1.5 font-mono text-base tracking-widest"
        />
        <div className="flex justify-end gap-2">
          <Button type="submit" size="sm" loading={busy} disabled={pin.length < 6}>
            {pinSet ? "Unlock" : "Set PIN"}
          </Button>
        </div>
      </form>
    </Overlay>
  );
}

function SettingsDialog({
  baseUrl,
  unlocked,
  onClose,
}: {
  baseUrl: string;
  unlocked: boolean;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<"accounts" | "tokens">("accounts");
  return (
    <Overlay onClose={onClose}>
      <div className="flex items-center justify-between">
        <h2 className="font-semibold">Trading settings</h2>
        <Button variant="ghost" size="sm" onClick={onClose}>
          Close
        </Button>
      </div>
      <div className="flex gap-1 border-b border-border pb-1">
        {(["accounts", "tokens"] as const).map((name) => (
          <button
            key={name}
            type="button"
            onClick={() => setTab(name)}
            className={
              tab === name
                ? "rounded-md bg-secondary px-2 py-1 text-xs font-medium"
                : "rounded-md px-2 py-1 text-xs text-muted-foreground hover:bg-secondary/60"
            }
          >
            {name === "accounts" ? "Accounts" : "API tokens"}
          </button>
        ))}
      </div>
      <div className="max-h-[65vh] overflow-y-auto pr-1">
        {tab === "accounts" ? (
          <AccountsTab baseUrl={baseUrl} />
        ) : (
          <TokensTab baseUrl={baseUrl} unlocked={unlocked} />
        )}
      </div>
    </Overlay>
  );
}

function AccountsTab({ baseUrl }: { baseUrl: string }) {
  const [accounts, setAccounts] = useState<OcdAccount[] | null>(null);
  const [showForm, setShowForm] = useState(false);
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
      if (result.ok) toast.success(account.label, "Connection works");
      else toast.error(account.label, result.error ?? "Connection failed");
    } catch (error) {
      toast.error(account.label, messageOf(error));
    }
  }

  return (
    <div className="space-y-2 pt-2">
      {accounts === null ? (
        <p className="text-xs text-muted-foreground">Loading…</p>
      ) : accounts.length === 0 ? (
        <p className="text-xs text-muted-foreground">No accounts yet.</p>
      ) : (
        <ul className="space-y-1">
          {accounts.map((account) => (
            <li
              key={account.id}
              className="rounded-md border border-border/60 px-2 py-1.5 text-xs"
            >
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="font-medium">{account.label}</span>
                <span className="text-muted-foreground">
                  {account.platform} · {account.mode}
                </span>
                <span className={account.tradingEnabled ? "text-primary" : "text-muted-foreground"}>
                  {account.tradingEnabled ? "trading on" : "trading off"}
                </span>
                <span className="text-muted-foreground">
                  {account.hasSecret ? "credential saved" : "no credential"}
                </span>
              </div>
              <div className="mt-1 flex flex-wrap gap-1">
                <Button size="sm" variant="outline" onClick={() => void test(account)}>
                  Test
                </Button>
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
          onSaved={async () => {
            setShowForm(false);
            await load();
          }}
          onCancel={() => setShowForm(false)}
        />
      ) : (
        <Button size="sm" onClick={() => setShowForm(true)}>
          Add account
        </Button>
      )}
    </div>
  );
}

function NewAccountForm({
  baseUrl,
  onSaved,
  onCancel,
}: {
  baseUrl: string;
  onSaved: () => Promise<void>;
  onCancel: () => void;
}) {
  const [label, setLabel] = useState("");
  const [platform, setPlatform] = useState<string>(PLATFORMS[0]);
  const [mode, setMode] = useState<OcdAccount["mode"]>("demo");
  const [credential, setCredential] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    try {
      await accountsApi.create(baseUrl, {
        label: label.trim(),
        platform,
        mode,
        credential: credential || undefined,
      });
      setCredential("");
      toast.success("Account saved", label.trim());
      await onSaved();
    } catch (error) {
      toast.error("Account not saved", messageOf(error));
    } finally {
      setBusy(false);
    }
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
        className="w-full rounded-md border border-border bg-background px-2 py-1 text-xs"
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
            className="w-full rounded-md border border-border bg-background px-2 py-1 text-xs"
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
            Mode
          </label>
          <select
            id="account-mode"
            value={mode}
            onChange={(event) => setMode(event.target.value as OcdAccount["mode"])}
            className="w-full rounded-md border border-border bg-background px-2 py-1 text-xs"
          >
            {MODES.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
        </div>
      </div>
      <label className="block text-xs font-medium" htmlFor="account-password">
        Password
      </label>
      <input
        id="account-password"
        type="password"
        autoComplete="new-password"
        value={credential}
        onChange={(event) => setCredential(event.target.value)}
        className="w-full rounded-md border border-border bg-background px-2 py-1 text-xs"
      />
      <div className="flex justify-end gap-2">
        <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" loading={busy} disabled={label.trim().length === 0}>
          Save account
        </Button>
      </div>
    </form>
  );
}

function TokensTab({ baseUrl, unlocked }: { baseUrl: string; unlocked: boolean }) {
  const [tokens, setTokens] = useState<OcdToken[] | null>(null);
  const [minted, setMinted] = useState<string | null>(null);
  const [showForm, setShowForm] = useState(false);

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

  async function revoke(id: string) {
    try {
      await tokensApi.revoke(baseUrl, id);
      await load();
    } catch (error) {
      toast.error("Revoke failed", messageOf(error));
    }
  }

  return (
    <div className="space-y-2 pt-2 text-xs">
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
        <p className="text-muted-foreground">No API tokens yet.</p>
      ) : (
        <ul className="space-y-1">
          {tokens.map((token) => (
            <li
              key={token.id}
              className="flex flex-wrap items-center gap-1.5 rounded-md border border-border/60 px-2 py-1.5"
            >
              <span className="font-medium">{token.label}</span>
              <code className="text-muted-foreground">{token.prefix}…</code>
              <span className="text-muted-foreground">{token.scopes.join(", ")}</span>
              {token.scopes.includes("trade") && (
                <span className="text-muted-foreground">
                  max {token.maxLots ?? 0} lots · {token.symbols.join(", ")}
                </span>
              )}
              <Button size="sm" variant="destructive" onClick={() => void revoke(token.id)}>
                Revoke
              </Button>
            </li>
          ))}
        </ul>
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
      <fieldset className="space-y-1">
        <legend className="font-medium">Scopes</legend>
        {["read", "journal", "trade"].map((scope) => (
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

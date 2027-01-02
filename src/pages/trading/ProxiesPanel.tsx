/**
 * Settings → Sources → Proxies (docs/ROADMAP.md → 66.1).
 *
 * A profile is a name, a kind, an address and an optional login; the password
 * is typed once and never shown again. "Test" runs the terminal's own handshake
 * to a host the owner types, so the answer is what the feed would see, not a
 * third party's "what is my address" guess.
 */

import { useEffect, useState } from "react";
import { errorText, useOcdAuth } from "../../ocd/auth.ts";
import { OpenNetworkNotice } from "../../ocd/OpenNetwork.tsx";
import { Loader2, Pencil, Plus, Trash2, Zap } from "lucide-react";

import {
  createProxy,
  deleteProxy,
  listProxies,
  patchProxy,
  PROXY_KINDS,
  testProxy,
  type ProxyKind,
  type ProxyProfile,
} from "../../ocd/proxies.ts";

interface Form {
  name: string;
  kind: ProxyKind;
  host: string;
  port: string;
  username: string;
  password: string;
}

const EMPTY: Form = { name: "", kind: "socks5h", host: "", port: "1080", username: "", password: "" };

export function ProxiesPanel({
  baseUrl = "",
  onChanged,
  showNotice = true,
}: {
  baseUrl?: string;
  /** The Sources rows above show a profile's last test; they reload on it. */
  onChanged?: () => void;
  showNotice?: boolean;
}) {
  const auth = useOcdAuth();
  const [rows, setRows] = useState<ProxyProfile[]>([]);
  const [editing, setEditing] = useState<ProxyProfile | "new" | null>(null);
  const [form, setForm] = useState<Form>(EMPTY);
  const [target, setTarget] = useState("");
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState("");

  const load = () =>
    listProxies(baseUrl || undefined).then(setRows, (problem: unknown) => {
      setError(errorText(problem, "the proxies are unavailable"));
    });

  useEffect(() => {
    void load();
    // The list is what the server says; one load per open is enough.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const start = (row: ProxyProfile | "new") => {
    setError("");
    setNote("");
    setEditing(row);
    setForm(
      row === "new"
        ? EMPTY
        : {
            name: row.name,
            kind: row.kind,
            host: row.host,
            port: String(row.port),
            username: row.username,
            password: "",
          },
    );
  };

  const submit = async () => {
    const port = Number(form.port);
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      setError("the port must be a whole number between 1 and 65535");
      return;
    }
    const body = {
      name: form.name,
      kind: form.kind,
      host: form.host,
      port: Number(form.port),
      username: form.username,
      // Empty on an edit means "keep what is stored"; the server treats
      // `""` as a delete, so only send it when the owner typed something.
      ...(form.password ? { password: form.password } : {}),
    };
    try {
      if (editing === "new") await createProxy(body, baseUrl || undefined);
      else if (editing) await patchProxy(editing.id, body, baseUrl || undefined);
      setEditing(null);
      setForm(EMPTY);
      await load();
      onChanged?.();
      setNote("saved");
    } catch (problem) {
      setError(errorText(problem));
    }
  };

  const remove = async (row: ProxyProfile) => {
    setBusy(row.id);
    try {
      await deleteProxy(row.id, baseUrl || undefined);
      await load();
      onChanged?.();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  const test = async (row: ProxyProfile) => {
    if (!target.trim()) {
      setNote("");
      setError("type the host the proxy should reach, then test");
      return;
    }
    setBusy(row.id);
    setError("");
    setNote("");
    try {
      const report = await testProxy(row.id, target.trim(), baseUrl || undefined);
      const line = report.ok ? report.detail ?? "ok" : report.error ?? "the test failed";
      const text = `${line} · ${report.ms} ms${report.errorClass ? ` · ${report.errorClass}` : ""}`;
      if (report.ok) setNote(text);
      else setError(text);
      // 66.4: the row's "last test" is the server's record, not this panel's.
      await load();
      onChanged?.();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  return (
    <div className="space-y-2 border-t border-outline pt-2">
      <div>
        <p className="text-[11px] font-medium text-foreground">Proxies</p>
        <p className="text-[11px] text-muted-foreground">
          Outbound routes for a source. The password is stored encrypted and never shown again; a
          proxy is only used once it is attached to a source.
        </p>
      </div>

      {rows.length === 0 && !editing && (
        <p className="text-[11px] text-muted-foreground">No proxy yet.</p>
      )}

      <ul className="space-y-1">
        {rows.map((row) => (
          <li key={row.id} className="rounded-control border border-outline bg-secondary/20 px-2 py-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-medium text-foreground">{row.name}</span>
                  <span className="text-[10px] text-muted-foreground">{row.kind}</span>
                  <span className="text-[10px] text-muted-foreground">
                    · {row.host}:{row.port}
                  </span>
                </div>
                <span className="text-[10px] text-muted-foreground">
                  {row.username ? `login ${row.username}` : "no login"}
                  {row.hasPassword ? " · password stored" : ""}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  onClick={() => void test(row)}
                  title="Test"
                  aria-label={`Test ${row.name}`}
                  className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  {busy === row.id ? (
                    <Loader2 className="icon-xs animate-spin" />
                  ) : (
                    <Zap className="icon-xs" />
                  )}
                </button>
                <button
                  onClick={() => start(row)}
                  title="Edit"
                  aria-label={`Edit ${row.name}`}
                  className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  <Pencil className="icon-xs" />
                </button>
                <button
                  onClick={() => void remove(row)}
                  title="Delete"
                  aria-label={`Delete ${row.name}`}
                  className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-red-400"
                >
                  <Trash2 className="icon-xs" />
                </button>
              </div>
            </div>
          </li>
        ))}
      </ul>

      {editing && (
        <div className="space-y-1 rounded-control border border-outline p-2">
          <label className="block text-[11px] text-muted-foreground">
            Name
            <input
              aria-label="Proxy name"
              value={form.name}
              onChange={(event) => setForm({ ...form, name: event.target.value })}
              className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
            />
          </label>
          <label className="block text-[11px] text-muted-foreground">
            Kind
            <select
              aria-label="Proxy kind"
              value={form.kind}
              onChange={(event) => setForm({ ...form, kind: event.target.value as ProxyKind })}
              className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
            >
              {PROXY_KINDS.map((kind) => (
                <option key={kind.id} value={kind.id} title={kind.help}>
                  {kind.label}
                </option>
              ))}
            </select>
          </label>
          <div className="flex gap-1">
            <label className="block flex-1 text-[11px] text-muted-foreground">
              Host
              <input
                aria-label="Proxy host"
                value={form.host}
                placeholder="127.0.0.1"
                onChange={(event) => setForm({ ...form, host: event.target.value })}
                className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
              />
            </label>
            <label className="block w-20 text-[11px] text-muted-foreground">
              Port
              <input
                aria-label="Proxy port"
                value={form.port}
                inputMode="numeric"
                onChange={(event) => setForm({ ...form, port: event.target.value })}
                className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
              />
            </label>
          </div>
          <div className="flex gap-1">
            <label className="block flex-1 text-[11px] text-muted-foreground">
              Username
              <input
                aria-label="Proxy username"
                value={form.username}
                onChange={(event) => setForm({ ...form, username: event.target.value })}
                className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
              />
            </label>
            <label className="block flex-1 text-[11px] text-muted-foreground">
              Password
              <input
                aria-label="Proxy password"
                type="password"
                value={form.password}
                placeholder={editing === "new" ? "" : "unchanged"}
                onChange={(event) => setForm({ ...form, password: event.target.value })}
                className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
              />
            </label>
          </div>
          <div className="flex gap-1 pt-0.5">
            <button
              onClick={() => void submit()}
              className="rounded-control border border-outline px-2 py-1 text-[11px] text-foreground hover:bg-secondary"
            >
              Save
            </button>
            <button
              onClick={() => {
                setEditing(null);
                setForm(EMPTY);
              }}
              className="rounded-control px-2 py-1 text-[11px] text-muted-foreground hover:bg-secondary"
            >
              Cancel
            </button>
          </div>
        </div>
      )}

      <div className="flex items-end gap-1">
        <label className="block flex-1 text-[11px] text-muted-foreground">
          Test reachability through a proxy to this host
          <input
            aria-label="Test target host"
            value={target}
            placeholder="api-fxtrade.oanda.com"
            onChange={(event) => setTarget(event.target.value)}
            className="mt-0.5 w-full rounded-control border border-outline bg-background px-1.5 py-1 text-[11px] text-foreground"
          />
        </label>
        {!editing && (
          <button
            onClick={() => start("new")}
            className="flex items-center gap-1 rounded-control border border-outline px-2 py-1 text-[11px] text-foreground hover:bg-secondary"
          >
            <Plus className="icon-xs" />
            Add proxy
          </button>
        )}
      </div>

      {showNotice && auth === "network" && <OpenNetworkNotice baseUrl={baseUrl} />}
      {error && <p className="text-[11px] text-red-500">{error}</p>}
      {note && <p className="text-[11px] text-emerald-500">{note}</p>}
    </div>
  );
}

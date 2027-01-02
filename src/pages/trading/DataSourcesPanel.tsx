/**
 * Settings → Sources, and the cTrader form of 50.2 (docs/ROADMAP.md → 50.6).
 *
 * Everything here is driven by the declarations `GET /api/sources/kinds`
 * returns: the kind picker, the environments, the fields and their help text.
 * This file knows no vendor, so a kind added on the server appears here as a
 * new option without an edit.
 *
 * A secret field is a password input, empty every time the form opens, and
 * "Replace key" always starts empty — the server never sends a value back.
 */

import { useEffect, useState } from "react";
import { Loader2, Pencil, Plus, Trash2, Zap } from "lucide-react";

import { ProxiesPanel } from "./ProxiesPanel.tsx";
import { errorText, useOcdAuth } from "../../ocd/auth.ts";
import { OpenNetworkNotice } from "../../ocd/OpenNetwork.tsx";
import { listProxies, type ProxyProfile } from "../../ocd/proxies.ts";
import {
  createSource,
  deleteSource,
  emptyFields,
  listSourceKinds,
  listSources,
  lastTickLabel,
  listSymbols,
  patchSource,
  testSource,
  type MarketSymbol,
  type Source,
  type SourceKind,
} from "../../ocd/sources.ts";

const STATUS_STYLE: Record<string, string> = {
  ok: "text-emerald-500",
  "auth failed": "text-red-500",
  unreachable: "text-amber-500",
  proxy_error: "text-amber-500",
  new: "text-muted-foreground",
  imported: "text-muted-foreground",
  failed: "text-red-500",
};

/** The last owner-run test of the route a source uses (66.4). */
function routeTest(source: Source, proxies: ProxyProfile[]): string {
  const profile = proxies.find((candidate) => candidate.id === source.proxyUsed);
  if (!profile || profile.lastTestAt === 0) return "";
  return profile.lastTestError ? ` · last test: ${profile.lastTestError}` : " · last test ok";
}

/** `EURUSD` out of `ctrader:EURUSD`, for the chip's text. */
function shortName(id: string): string {
  const [, body] = id.split(":");
  return body ?? id;
}

/**
 * The row's symbol list (docs/ROADMAP.md → 50.9): chips for what will stream,
 * a search over the venue's own list, and nothing stored when it stays empty
 * (the kind's defaults then apply). The server validates the final list and
 * names the nearest symbol on a typo.
 */
function SymbolPicker({
  kind,
  symbols,
  setSymbols,
  universe,
}: {
  kind: SourceKind;
  symbols: string[];
  setSymbols: (value: string[]) => void;
  universe: MarketSymbol[];
}) {
  const [query, setQuery] = useState("");
  const rows = universe.filter((symbol) => symbol.source === kind.id);
  const needle = query.trim().toLowerCase();
  const matches = needle
    ? rows
        .filter(
          (symbol) =>
            symbol.id.toLowerCase().includes(needle) ||
            symbol.name.toLowerCase().includes(needle),
        )
        .slice(0, 8)
    : [];
  const add = (id: string) => {
    if (!symbols.includes(id)) setSymbols([...symbols, id]);
    setQuery("");
  };
  return (
    <div className="space-y-1 pt-0.5">
      <span className="block text-[11px] text-muted-foreground">Symbols</span>
      <div className="flex flex-wrap gap-1">
        {symbols.map((id) => (
          <button
            key={id}
            type="button"
            aria-label={`Remove ${id}`}
            onClick={() => setSymbols(symbols.filter((kept) => kept !== id))}
            className="rounded-control bg-secondary px-1.5 py-0.5 text-[10px] text-foreground hover:bg-secondary/70"
            title={`Remove ${id}`}
          >
            {shortName(id)} ×
          </button>
        ))}
        {symbols.length === 0 && (
          <span className="text-[10px] text-muted-foreground/70">
            Empty: the feed&apos;s defaults.
          </span>
        )}
      </div>
      <input
        aria-label="Symbol search"
        placeholder="Search the broker's symbols"
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs"
      />
      {matches.length > 0 && (
        <div className="flex flex-wrap gap-1">
          {matches.map((symbol) => (
            <button
              key={symbol.id}
              type="button"
              aria-label={`Add ${symbol.id}`}
              onClick={() => add(symbol.id)}
              className="rounded-control border border-outline px-1.5 py-0.5 text-[10px] text-foreground hover:bg-secondary"
            >
              {symbol.name}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

function KindForm({
  kind,
  label,
  setLabel,
  environment,
  setEnvironment,
  fields,
  setFields,
  symbols,
  setSymbols,
  proxyId,
  setProxyId,
  proxies,
  universe,
  submitLabel,
  onSubmit,
  onCancel,
}: {
  kind: SourceKind;
  label: string;
  setLabel: (value: string) => void;
  environment: string;
  setEnvironment: (value: string) => void;
  fields: Record<string, string>;
  setFields: (value: Record<string, string>) => void;
  symbols: string[];
  setSymbols: (value: string[]) => void;
  proxyId: string;
  setProxyId: (value: string) => void;
  proxies: ProxyProfile[];
  universe: MarketSymbol[];
  submitLabel: string;
  onSubmit: () => void;
  onCancel: () => void;
}) {
  return (
    <form
      className="space-y-1.5 rounded-control border border-outline bg-secondary/30 p-2"
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit();
      }}
    >
      <input
        aria-label="Label"
        placeholder="e.g. Pepperstone demo, FTMO live"
        value={label}
        onChange={(event) => setLabel(event.target.value)}
        className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs"
      />
      {kind.environments.length > 0 && (
        <select
          aria-label="Environment"
          value={environment}
          onChange={(event) => setEnvironment(event.target.value)}
          className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs"
        >
          {kind.environments.map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </select>
      )}
      {kind.fields.map((field) => (
        <label key={field.key} className="block space-y-0.5">
          <span className="text-[11px] text-muted-foreground">
            {field.label}
            {field.required ? "" : " (optional)"}
          </span>
          <input
            aria-label={field.label}
            type={field.secret ? "password" : "text"}
            autoComplete={field.secret ? "new-password" : "off"}
            value={fields[field.key] ?? ""}
            onChange={(event) => setFields({ ...fields, [field.key]: event.target.value })}
            className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs"
          />
          {field.help && <span className="block text-[10px] text-muted-foreground/70">{field.help}</span>}
        </label>
      ))}
      <label className="block space-y-0.5">
        <span className="text-[11px] text-muted-foreground">Connection route</span>
        <select
          aria-label="Connection route"
          value={proxyId}
          onChange={(event) => setProxyId(event.target.value)}
          className="w-full rounded-control border border-outline bg-background px-2 py-1 text-xs"
        >
          <option value="">Global default</option>
          <option value="direct">Direct, no proxy</option>
          {/* A deleted profile keeps its id on the row; showing it beats a
              blank select that would silently reset the route on save (66.2). */}
          {proxyId !== "" &&
            proxyId !== "direct" &&
            !proxies.some((proxy) => proxy.id === proxyId) && (
              <option value={proxyId}>Missing proxy — pick another</option>
            )}
          {proxies.map((proxy) => (
            <option key={proxy.id} value={proxy.id}>
              {proxy.name} ({proxy.kind})
            </option>
          ))}
        </select>
      </label>
      <SymbolPicker
        kind={kind}
        symbols={symbols}
        setSymbols={setSymbols}
        universe={universe}
      />
      <div className="flex items-center gap-2 pt-0.5">
        <button
          type="submit"
          disabled={label.trim() === ""}
          className="rounded-control bg-primary/20 px-2 py-1 text-[11px] text-primary hover:bg-primary/30 disabled:opacity-50"
        >
          {submitLabel}
        </button>
        <button
          type="button"
          onClick={onCancel}
          className="text-[11px] text-muted-foreground hover:text-foreground"
        >
          Cancel
        </button>
      </div>
    </form>
  );
}

export function DataSourcesTab({ baseUrl = "" }: { baseUrl?: string }) {
  const auth = useOcdAuth();
  const [sources, setSources] = useState<Source[]>([]);
  const [kinds, setKinds] = useState<SourceKind[]>([]);
  const [adding, setAdding] = useState<SourceKind | null>(null);
  const [replacing, setReplacing] = useState<Source | null>(null);
  const [label, setLabel] = useState("");
  const [environment, setEnvironment] = useState("");
  const [fields, setFields] = useState<Record<string, string>>({});
  const [symbols, setSymbols] = useState<string[]>([]);
  const [proxyId, setProxyId] = useState("");
  const [proxies, setProxies] = useState<ProxyProfile[]>([]);
  const [universe, setUniverse] = useState<MarketSymbol[]>([]);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState("");

  // State is written from the promise callbacks, so the effect itself stays
  // free of a synchronous render (the same shape `DataTab` uses).
  const load = () =>
    Promise.all([
      listSources(baseUrl || undefined),
      listSourceKinds(baseUrl || undefined),
      // The route list is a convenience: a source may keep the global default
      // when this call fails, so it never blocks the screen (66.2).
      listProxies(baseUrl || undefined).catch(() => [] as ProxyProfile[]),
    ]).then(
      ([rows, declared, routes]) => {
        setSources(rows);
        setKinds(declared);
        setProxies(routes);
      },
      (problem: unknown) => {
        setError(errorText(problem, "the sources are unavailable"));
      },
    );

  useEffect(() => {
    void load();
    // The list is what the server says; reloading on every open is enough.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const open = async (kind: SourceKind) => {
    setError("");
    setNote("");
    // A public venue has nothing to fill in: one click is the whole add.
    if (kind.fields.length === 0) {
      try {
        await createSource(
          { kind: kind.id, label: kind.label, environment: kind.environments[0] ?? "" },
          baseUrl || undefined,
        );
        await load();
        setNote("saved");
      } catch (problem) {
        setError(errorText(problem));
      }
      return;
    }
    setReplacing(null);
    setAdding(kind);
    // The label is the user's own name for this account (50.8), never the
    // broker's name filled in for him.
    setLabel("");
    setEnvironment(kind.environments[0] ?? "");
    setFields(emptyFields(kind));
    setSymbols([]);
    if (universe.length === 0) {
      // The broker's universe is only needed once a form opens; a failed
      // fetch leaves the search empty, never blocks the form.
      listSymbols(baseUrl || undefined).then(setUniverse, () => undefined);
    }
  };

  const closeForm = () => {
    setAdding(null);
    setReplacing(null);
    setLabel("");
    setEnvironment("");
    setFields({});
    setSymbols([]);
    setProxyId("");
  };

  const submit = async () => {
    if (!adding) return;
    const body = {
      kind: adding.id,
      label,
      environment,
      fields: { ...fields },
      symbols,
      proxyId: proxyId || undefined,
    };
    try {
      await createSource(body, baseUrl || undefined);
      // Nothing typed survives a save: a secret is written once and shown never.
      closeForm();
      await load();
      setNote("saved");
    } catch (problem) {
      setError(errorText(problem));
    }
  };

  const replace = async () => {
    if (!replacing) return;
    try {
      await patchSource(
        replacing.id,
        { fields: { ...fields }, symbols, proxyId },
        baseUrl || undefined,
      );
      closeForm();
      await load();
      setNote("key replaced");
    } catch (problem) {
      setError(errorText(problem));
    }
  };

  const startReplace = (source: Source) => {
    const kind = kinds.find((candidate) => candidate.id === source.kind);
    if (!kind) return;
    setError("");
    setNote("");
    setAdding(null);
    setReplacing(source);
    setLabel(source.label);
    setEnvironment(source.environment);
    setFields(emptyFields(kind));
    setSymbols(source.symbols ?? []);
    setProxyId(source.proxyId ?? "");
    if (universe.length === 0) {
      listSymbols(baseUrl || undefined).then(setUniverse, () => undefined);
    }
  };

  // The per-row fallback (66.4): off unless the owner turns it on.
  const toggleFallback = async (source: Source) => {
    setBusy(source.id);
    try {
      await patchSource(
        source.id,
        { fallbackDirect: !source.fallbackDirect },
        baseUrl || undefined,
      );
      await load();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  const toggle = async (source: Source) => {
    setBusy(source.id);
    try {
      await patchSource(source.id, { enabled: !source.enabled }, baseUrl || undefined);
      await load();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  const remove = async (source: Source) => {
    setBusy(source.id);
    try {
      await deleteSource(source.id, baseUrl || undefined);
      await load();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  const test = async (source: Source) => {
    setBusy(source.id);
    setError("");
    setNote("");
    try {
      const result = await testSource(source.id, baseUrl || undefined);
      if (result.ok) setNote(result.detail ?? "ok");
      else setError(result.error ?? "the test failed");
      await load();
    } catch (problem) {
      setError(errorText(problem));
    } finally {
      setBusy("");
    }
  };

  const activeKind = replacing
    ? kinds.find((kind) => kind.id === replacing.kind) ?? null
    : adding;

  return (
    <div className="space-y-2 text-xs">
      <p className="text-[11px] text-muted-foreground">
        Where the terminal reads prices and candles from. Keys are stored encrypted and never
        shown again; the environment variables of the old build are a first-run seed only.
      </p>

      {sources.length === 0 && !adding && (
        <p className="text-[11px] text-muted-foreground">No source yet.</p>
      )}

      <ul className="space-y-1">
        {sources.map((source) => (
          <li
            key={source.id}
            className="rounded-control border border-outline bg-secondary/20 px-2 py-1.5"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-medium text-foreground">{source.label}</span>
                  <span className="text-[10px] text-muted-foreground">{source.kind}</span>
                  {source.environment && (
                    <span className="text-[10px] text-muted-foreground">· {source.environment}</span>
                  )}
                  {source.enabled && (
                    <span className="text-[10px] text-muted-foreground">
                      · {lastTickLabel(source.lastTick)}
                    </span>
                  )}
                  {!source.enabled && (
                    <span className="text-[10px] text-amber-500">· disabled</span>
                  )}
                </div>
                <div className={STATUS_STYLE[source.status] ?? "text-muted-foreground"}>
                  <span className="text-[10px]">
                    {source.status.replace("_", " ")}
                    {source.status === "proxy_error" && source.statusDetail
                      ? ` (${source.statusDetail})`
                      : ""}
                  </span>
                </div>
                <div className="text-[10px] text-muted-foreground">
                  {source.proxyName || "Global default"}
                  {routeTest(source, proxies)}
                  {source.fallbackDirect ? " · fallback direct" : ""}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                <button
                  onClick={() => void test(source)}
                  title="Test"
                  aria-label={`Test ${source.label}`}
                  className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  {busy === source.id ? (
                    <Loader2 className="icon-xs animate-spin" />
                  ) : (
                    <Zap className="icon-xs" />
                  )}
                </button>
                {kinds.find((kind) => kind.id === source.kind)?.fields.length ? (
                  <button
                    onClick={() => startReplace(source)}
                    title="Replace key"
                    aria-label={`Replace key for ${source.label}`}
                    className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    <Pencil className="icon-xs" />
                  </button>
                ) : null}
                <button
                  onClick={() => void toggleFallback(source)}
                  title="Go direct when the proxy fails"
                  aria-label={`Toggle proxy fallback for ${source.label}`}
                  className="rounded-control px-1.5 py-0.5 text-[10px] text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  {source.fallbackDirect ? "Fallback on" : "Fallback off"}
                </button>
                <button
                  onClick={() => void toggle(source)}
                  className="rounded-control px-1.5 py-0.5 text-[10px] text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  {source.enabled ? "Disable" : "Enable"}
                </button>
                <button
                  onClick={() => void remove(source)}
                  title="Delete"
                  aria-label={`Delete ${source.label}`}
                  className="rounded-control p-1 text-muted-foreground hover:bg-secondary hover:text-red-400"
                >
                  <Trash2 className="icon-xs" />
                </button>
              </div>
            </div>
          </li>
        ))}
      </ul>

      {activeKind && (
        <KindForm
          kind={activeKind}
          label={label}
          setLabel={setLabel}
          environment={environment}
          setEnvironment={setEnvironment}
          fields={fields}
          setFields={setFields}
          symbols={symbols}
          setSymbols={setSymbols}
          proxyId={proxyId}
          setProxyId={setProxyId}
          proxies={proxies}
          universe={universe}
          submitLabel={replacing ? "Replace key" : "Save"}
          onSubmit={() => void (replacing ? replace() : submit())}
          onCancel={closeForm}
        />
      )}

      {auth === "network" && <OpenNetworkNotice baseUrl={baseUrl} />}
      {error && <p className="text-[11px] text-red-500">{error}</p>}
      {note && <p className="text-[11px] text-emerald-500">{note}</p>}

      {!adding && !replacing && (
        <div className="space-y-1 pt-1">
          <p className="text-[11px] text-muted-foreground">Add a source</p>
          <div className="flex flex-wrap gap-1">
            {kinds.map((kind) => (
              <button
                key={kind.id}
                onClick={() => void open(kind)}
                className="flex items-center gap-1 rounded-control border border-outline px-2 py-1 text-[11px] text-foreground hover:bg-secondary"
                title={kind.help}
              >
                <Plus className="icon-xs" />
                {kind.label}
              </button>
            ))}
          </div>
        </div>
      )}

      <ProxiesPanel baseUrl={baseUrl} showNotice={false} onChanged={() => void load()} />
    </div>
  );
}

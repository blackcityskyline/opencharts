/**
 * Data sources, as the server declares them (docs/ROADMAP.md → 50.4, 50.6).
 *
 * The settings screen holds no per-vendor knowledge: it renders the field list
 * `GET /api/sources/kinds` returns, so a kind added to the server's table shows
 * up here without a change in this file.
 */

import { ocdBaseUrl } from "./alerts.ts";
import { setAuth } from "./auth.ts";
import { ApiFailure } from "./trading.ts";

export interface SourceField {
  key: string;
  label: string;
  secret: boolean;
  required: boolean;
  help: string;
  /** The vendor page where the value is created; empty for none. */
  link: string;
}

export interface SourceKind {
  id: string;
  label: string;
  help: string;
  /** Empty for a public venue: no switch, no fields. */
  environments: string[];
  fields: SourceField[];
}

export interface Source {
  id: string;
  kind: string;
  label: string;
  environment: string;
  enabled: boolean;
  /** `new`, `ok`, `auth failed`, `unreachable`, `proxy_error`. */
  status: string;
  /** The class of the last proxy failure when `status` is `proxy_error` (66.4). */
  statusDetail: string;
  hasSecret: boolean;
  updatedAt: number;
  /** Terminal ids (`ctrader:EURUSD`); empty means the kind's defaults (50.9). */
  symbols: string[];
  /** Server seconds of the newest tick on this source (53.5); null = none. */
  lastTick?: number | null;
  /** The proxy this row leaves through (66.2): null is the global default. */
  proxyId?: string | null;
  /** This row may go direct when its proxy fails (66.4). */
  fallbackDirect: boolean;
  /** How the row leaves, in words (66.4): "Direct", "Global default — x". */
  proxyName: string;
  /** The profile the row actually uses; null for a direct route (66.4). */
  proxyUsed: string | null;
}

/** "tick 4 s ago", "no tick yet": the Sources page's last-tick line (53.5). */
export function lastTickLabel(lastTick: number | null | undefined, now = Date.now()): string {
  if (lastTick == null) return "no tick yet";
  const seconds = Math.max(0, Math.round(now / 1_000 - lastTick));
  if (seconds < 5) return "tick now";
  if (seconds < 60) return `tick ${seconds} s ago`;
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? `tick ${minutes} min ago` : `tick ${Math.floor(minutes / 60)} h ago`;
}

/** One row of `/api/symbols`, cut to what the symbol picker reads. */
export interface MarketSymbol {
  id: string;
  name: string;
  source: string;
  market: string;
}

export interface Probe {
  ok: boolean;
  detail?: string;
  error?: string;
}

export interface SourceBody {
  kind?: string;
  label?: string;
  environment?: string;
  enabled?: boolean;
  /** Replaces the whole field object; omitted leaves the stored one alone. */
  fields?: Record<string, string>;
  /** Replaces the whole list; `[]` means the kind's defaults (50.9). */
  symbols?: string[];
  /** `null`/omitted is the global default, `""` resets to it, `direct` or a
   * proxy id selects one (66.2). */
  proxyId?: string | null;
  /** This row may go direct when its proxy fails (66.4). */
  fallbackDirect?: boolean;
}

/** The server's own message, never a credential: it is what the screen shows. */
async function failure(response: Response): Promise<ApiFailure> {
  const text = await response.text();
  try {
    const parsed = JSON.parse(text) as { error?: { code?: string; message?: string } };
    return new ApiFailure(
      parsed.error?.message ?? `ocd: ${response.status}`,
      parsed.error?.code,
    );
  } catch {
    return new ApiFailure(text || `ocd: ${response.status}`);
  }
}

/** Shared with the other settings clients (proxies, 66.1). */
export async function call<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) {
    const error = await failure(response);
    if (error.code === "session_required") setAuth("network");
    throw error;
  }
  return (await response.json()) as T;
}

export async function listSources(baseUrl = ocdBaseUrl()): Promise<Source[]> {
  return call<Source[]>(`${baseUrl}/api/sources`);
}

export async function listSourceKinds(baseUrl = ocdBaseUrl()): Promise<SourceKind[]> {
  return call<SourceKind[]>(`${baseUrl}/api/sources/kinds`);
}

export async function createSource(body: SourceBody, baseUrl = ocdBaseUrl()): Promise<Source> {
  return call<Source>(`${baseUrl}/api/sources`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function patchSource(
  id: string,
  body: SourceBody,
  baseUrl = ocdBaseUrl(),
): Promise<Source> {
  return call<Source>(`${baseUrl}/api/sources/${id}`, {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function deleteSource(id: string, baseUrl = ocdBaseUrl()): Promise<void> {
  await call<{ ok: boolean }>(`${baseUrl}/api/sources/${id}`, { method: "DELETE" });
}

/** The broker's whole tradable universe, for the symbol picker (50.9). */
export async function listSymbols(baseUrl = ocdBaseUrl()): Promise<MarketSymbol[]> {
  return call<MarketSymbol[]>(`${baseUrl}/api/symbols`);
}

export async function testSource(id: string, baseUrl = ocdBaseUrl()): Promise<Probe> {
  return call<Probe>(`${baseUrl}/api/sources/${id}/test`, { method: "POST" });
}

/** The empty field object a form starts from: nothing is ever prefilled. */
export function emptyFields(kind: SourceKind | null): Record<string, string> {
  const fields: Record<string, string> = {};
  for (const field of kind?.fields ?? []) fields[field.key] = "";
  return fields;
}

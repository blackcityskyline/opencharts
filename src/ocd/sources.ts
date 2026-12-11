/**
 * Data sources, as the server declares them (docs/ROADMAP.md → 50.4, 50.6).
 *
 * The settings screen holds no per-vendor knowledge: it renders the field list
 * `GET /api/sources/kinds` returns, so a kind added to the server's table shows
 * up here without a change in this file.
 */

import { ocdBaseUrl } from "./alerts.ts";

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
  /** `new`, `ok`, `auth failed`, `unreachable`. */
  status: string;
  hasSecret: boolean;
  updatedAt: number;
  /** Terminal ids (`ctrader:EURUSD`); empty means the kind's defaults (50.9). */
  symbols: string[];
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
}

/** The server's own message, never a credential: it is what the screen shows. */
async function failure(response: Response): Promise<Error> {
  const text = await response.text();
  try {
    const parsed = JSON.parse(text) as { error?: { message?: string } };
    return new Error(parsed.error?.message ?? `ocd: ${response.status}`);
  } catch {
    return new Error(text || `ocd: ${response.status}`);
  }
}

async function call<T>(url: string, init?: RequestInit): Promise<T> {
  const response = await fetch(url, { credentials: "include", ...init });
  if (!response.ok) throw await failure(response);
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

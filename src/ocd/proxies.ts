/**
 * Outbound proxy profiles (docs/ROADMAP.md → 66.1).
 *
 * The password is write-only: it goes out in a create or a patch and the server
 * never sends it back, so there is nothing to prefill and nothing to keep.
 */

import { ocdBaseUrl } from "./alerts.ts";
import { call } from "./sources.ts";

export type ProxyKind = "http" | "socks5" | "socks5h";

export const PROXY_KINDS: Array<{ id: ProxyKind; label: string; help: string }> = [
  { id: "http", label: "HTTP (CONNECT)", help: "A CONNECT tunnel, the common case" },
  { id: "socks5", label: "SOCKS5", help: "The name is resolved on this machine" },
  { id: "socks5h", label: "SOCKS5 (remote DNS)", help: "The proxy resolves the name: no DNS leak" },
];

export interface ProxyProfile {
  id: string;
  name: string;
  kind: ProxyKind;
  host: string;
  port: number;
  username: string;
  /** A password is stored; its value is never sent. */
  hasPassword: boolean;
  createdAt: number;
  /** When the owner last tested it; `0` means never (66.4). */
  lastTestAt: number;
  /** Empty when that test passed; otherwise the class it failed with (66.4). */
  lastTestError: string;
}

export interface ProxyBody {
  name?: string;
  kind?: ProxyKind;
  host?: string;
  port?: number;
  username?: string;
  /** Omitted keeps the stored one, `""` deletes it. */
  password?: string;
}

export interface ProxyReport {
  ok: boolean;
  ms: number;
  detail?: string;
  error?: string;
  /** `connect`, `auth`, `timeout`, `dns`, `proxy`, `http`. */
  errorClass?: string;
}

export async function listProxies(baseUrl = ocdBaseUrl()): Promise<ProxyProfile[]> {
  return call<ProxyProfile[]>(`${baseUrl}/api/proxies`);
}

export async function createProxy(body: ProxyBody, baseUrl = ocdBaseUrl()): Promise<ProxyProfile> {
  return call<ProxyProfile>(`${baseUrl}/api/proxies`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function patchProxy(
  id: string,
  body: ProxyBody,
  baseUrl = ocdBaseUrl(),
): Promise<ProxyProfile> {
  return call<ProxyProfile>(`${baseUrl}/api/proxies/${id}`, {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export async function deleteProxy(id: string, baseUrl = ocdBaseUrl()): Promise<void> {
  await call<{ ok: boolean }>(`${baseUrl}/api/proxies/${id}`, { method: "DELETE" });
}

/** Tunnel to `host:port` through the profile; the server reports the class. */
export async function testProxy(
  id: string,
  host: string,
  baseUrl = ocdBaseUrl(),
): Promise<ProxyReport> {
  return call<ProxyReport>(`${baseUrl}/api/proxies/${id}/test`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ host }),
  });
}

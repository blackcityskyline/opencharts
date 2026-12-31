/**
 * Trading-protection and account API for the ocd build (docs/ROADMAP.md → 39.6).
 *
 * Everything here is a thin `fetch` wrapper: the server owns the rules, the UI
 * only shows what `/api/trading/state` says and sends the owner's intent. A
 * failure carries the server's message, never a credential.
 */

export interface TradingAccountSummary {
  id: string;
  label: string;
  platform: string;
  broker?: string | null;
  mode: "demo" | "live" | "prop";
  login?: string | null;
  currency?: string | null;
  balance?: number | null;
  equity?: number | null;
  marginUsed?: number | null;
  freeMargin?: number | null;
  connected: boolean;
  tradingEnabled: boolean;
  /** 77.1: connected, disabled, unlinked or unavailable. */
  status?: string;
  statusReason?: string;
  lastUpdate?: number | null;
}

export interface TradingState {
  pinSet: boolean;
  unlocked: boolean;
  killSwitch: boolean;
  idleSecs: number;
  accounts?: TradingAccountSummary[];
}

export interface OcdAccount {
  id: string;
  label: string;
  platform: string;
  mode: "demo" | "live" | "prop";
  groupName: string;
  tags: string[];
  policyNote: string;
  hasSecret: boolean;
  tradingEnabled: boolean;
  /** Lab status (52.1): `finished` accounts are read-only. */
  status?: string;
  createdAt: number;
  /** cTrader accounts only (docs/ROADMAP.md → 50.1): metadata, never a key. */
  connected?: boolean;
  environment?: string;
  login?: string;
  broker?: string;
  /** 73.18: the cTrader data source whose credential this account reuses. */
  credentialSource?: string;
  expiresAt?: number;
  lastOk?: number;
  /** The route (66.5): the stored choice and the label a human reads. */
  proxyId?: string | null;
  fallbackDirect?: boolean;
  proxyName?: string;
  proxyUsed?: string | null;
}

/** One trader account `POST /api/accounts/:id/test` returned. */
export interface TraderAccount {
  ctidTraderAccountId: number;
  isLive: boolean;
  traderLogin: number;
  brokerTitleShort: string;
}

/** The cTrader credential object; the server re-encrypts it and never echoes. */
export interface CtraderFields {
  client_id: string;
  client_secret: string;
  access_token: string;
  refresh_token?: string;
  environment: "demo" | "live";
  login?: string;
}

/** One audited call of an agent, for the Settings list (51.5). */
export interface AgentCall {
  ts: number;
  tool: string;
  result: string;
}

export interface OcdToken {
  id: string;
  label: string;
  prefix: string;
  scopes: string[];
  maxLots: number | null;
  symbols: string[];
  createdAt: number;
  lastUsedAt: number | null;
  /** 51.5 — the agent view. `allowedAccounts` empty means every account. */
  kind: string;
  allowedAccounts: string[];
  rateLimitPerMinute: number;
  dailyQuota: number;
  callsToday: number;
  recentCalls: AgentCall[];
  /** 51.8 — one row per account the agent may trade on with a mode. */
  modes: { accountId: string; mode: string; uiMoney: boolean }[];
}

/** A refused request; `code` is the server's, for the paths that branch on it. */
export class ApiFailure extends Error {
  code: string | undefined;
  status: number;
  attemptsLeft?: number;

  constructor(message: string, code?: string, status = 0, attemptsLeft?: number) {
    super(message);
    this.name = "ApiFailure";
    this.code = code;
    this.status = status;
    this.attemptsLeft = attemptsLeft;
  }
}

export function codeOf(error: unknown): string | undefined {
  return error instanceof ApiFailure ? error.code : undefined;
}

import { setAuth } from "./auth.ts";

export async function call<T>(baseUrl: string, path: string, init: RequestInit = {}): Promise<T> {
  const response = await fetch(`${baseUrl}/api${path}`, {
    credentials: "include",
    headers: init.body ? { "content-type": "application/json" } : undefined,
    ...init,
  });
  const payload = (await response.json().catch(() => null)) as
    | (T & { error?: { code?: string; message?: string } })
    | null;
  if (!response.ok) {
    if (payload?.error?.code === "session_required") setAuth("network");
    const error = payload?.error as
      | {
          code?: string;
          message?: string;
          attemptsLeft?: unknown;
          attemptsRemaining?: unknown;
          remainingAttempts?: unknown;
        }
      | undefined;
    const rawAttempts =
      error?.attemptsLeft ?? error?.attemptsRemaining ?? error?.remainingAttempts;
    const attemptsLeft =
      typeof rawAttempts === "number" && Number.isFinite(rawAttempts) ? rawAttempts : undefined;
    throw new ApiFailure(
      error?.message ?? `Request failed (${response.status})`,
      error?.code,
      response.status,
      attemptsLeft,
    );
  }
  return payload as T;
}

export const tradingApi = {
  state: (baseUrl: string) => call<TradingState>(baseUrl, "/trading/state"),
  setPin: (baseUrl: string, pin: string, currentPin?: string) =>
    call<{ ok: true }>(baseUrl, "/trading/pin", {
      method: "POST",
      body: JSON.stringify(currentPin ? { pin, currentPin } : { pin }),
    }),
  unlock: (baseUrl: string, pin: string) =>
    call<{ ok: true; idleSecs: number }>(baseUrl, "/trading/unlock", {
      method: "POST",
      body: JSON.stringify({ pin }),
    }),
  lock: (baseUrl: string) => call<{ ok: true }>(baseUrl, "/trading/lock", { method: "POST" }),
  kill: (baseUrl: string) => call<{ ok: true }>(baseUrl, "/trading/kill", { method: "POST" }),
};

/** 51.7: a draft an agent proposed, as the owner's confirmation sheet shows it. */
export interface OrderDraft {
  id: string;
  accountId: string;
  accountLabel: string | null;
  /** `agent:<token id>`; the Settings list shows the token's label instead. */
  origin: string;
  symbol: string;
  side: string;
  kind: string;
  lots: number;
  price: number | null;
  stop: number | null;
  take: number | null;
  note: string;
  riskMoney: number | null;
  riskPercent: number | null;
  createdAt: number;
  expiresAt: number;
}

export const draftsApi = {
  list: (baseUrl: string) => call<{ drafts: OrderDraft[] }>(baseUrl, "/trading/drafts"),
  confirm: (baseUrl: string, draft: OrderDraft) =>
    call<{ executed: true; order: unknown }>(baseUrl, `/trading/drafts/${draft.id}/confirm`, {
      method: "POST",
      headers: { "x-ocd-account": draft.accountId },
    }),
  reject: (baseUrl: string, draft: OrderDraft) =>
    call<{ id: string; state: string }>(baseUrl, `/trading/drafts/${draft.id}/reject`, {
      method: "POST",
      headers: { "x-ocd-account": draft.accountId },
    }),
};

/** 73.10: one pending agent script apply request, with the owner's diff. */
export interface ScriptApplyLine {
  op: "add" | "remove";
  line: number;
  text: string;
}

export interface ScriptApplyRequest {
  id: string;
  scriptId: string;
  scriptName: string;
  version: number;
  origin: string;
  createdAt: number;
  fromVersion?: number | null;
  diff: {
    lines: ScriptApplyLine[];
    removed: number;
    added: number;
    unchanged: boolean;
  };
}

/** 73.13: one server-stored script and its server-arm state. */
export interface ScriptSummary {
  id: string;
  name: string;
  kind: string;
  appliedVersion: number | null;
  createdAt: number;
  latestVersion: number | null;
  versionCount: number;
  armOnServer?: boolean;
  armLastRunAt?: number | null;
  armLastDurationMs?: number | null;
  armLastError?: string | null;
  armLimitFailures?: number;
}

export interface ArmedScript {
  scriptId: string;
  name: string;
  armOnServer: boolean;
  symbol: string | null;
  interval: string | null;
  inputs: Record<string, unknown>;
  appliedVersion: number | null;
  lastBarTime: number | null;
  lastRunAt: number | null;
  lastDurationMs: number | null;
  lastError: string | null;
  limitFailures: number;
}

export interface ArmScriptBody {
  enabled: boolean;
  symbol?: string;
  interval?: string;
  inputs?: Record<string, unknown>;
}

export const scriptsApi = {
  list: (baseUrl: string) =>
    call<{ requests: ScriptApplyRequest[] }>(baseUrl, "/scripts/apply-requests").then(
      (payload) => payload.requests,
    ),
  confirm: (baseUrl: string, id: string) =>
    call<{ id: string; scriptId: string; version: number; appliedVersion: number | null }>(
      baseUrl,
      `/scripts/apply-requests/${encodeURIComponent(id)}/confirm`,
      { method: "POST" },
    ),
  reject: (baseUrl: string, id: string) =>
    call<{ id: string; state: string }>(
      baseUrl,
      `/scripts/apply-requests/${encodeURIComponent(id)}/reject`,
      { method: "POST" },
    ),
  listScripts: (baseUrl: string) => call<ScriptSummary[]>(baseUrl, "/scripts"),
  armed: (baseUrl: string) =>
    call<{ armed: ArmedScript[]; limits: { perUser: number; total: number } }>(
      baseUrl,
      "/scripts/armed",
    ),
  arm: (baseUrl: string, id: string, body: ArmScriptBody) =>
    call<ArmedScript>(baseUrl, `/scripts/${encodeURIComponent(id)}/arm`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),
};

export interface UiMoneyBody {
  accountId: string;
  enabled: boolean;
  pin?: string;
  accountName?: string;
}

/** 51.9: the owner's switch for money commands through the terminal UI. */
export const agentsApi = {
  setUiMoney: (baseUrl: string, id: string, body: UiMoneyBody) =>
    call<{ accountId: string; uiMoney: boolean }>(
      baseUrl,
      `/trading/agents/${id}/ui-money`,
      { method: "POST", body: JSON.stringify(body) },
    ),
  stopAll: (baseUrl: string) =>
    call<{ ok: true; paused: number; scriptsDisarmed: number; keysCleared: number }>(
      baseUrl,
      "/trading/agents/stop-all",
      { method: "POST" },
    ),
};

export interface NewAccount {
  label: string;
  platform: string;
  mode: OcdAccount["mode"];
  credential?: string | CtraderFields;
  /** 73.18: reuse a connected cTrader data source instead of a credential. */
  credentialSource?: string;
  /** The chosen `traderLogin`, written without touching the pair. */
  login?: string;
  tradingEnabled?: boolean;
  confirmLive?: boolean;
}

/** 66.5: an account's route; a live account's change also needs the PIN. */
export interface AccountRoute {
  /** `""` = the global default, `"direct"` = no proxy, else a profile id. */
  proxyId: string;
  fallbackDirect: boolean;
  pin?: string;
}

export const accountsApi = {
  list: (baseUrl: string) => call<OcdAccount[]>(baseUrl, "/accounts"),
  create: (baseUrl: string, body: NewAccount) =>
    call<OcdAccount>(baseUrl, "/accounts", { method: "POST", body: JSON.stringify(body) }),
  patch: (baseUrl: string, id: string, body: Partial<NewAccount>) =>
    call<OcdAccount>(baseUrl, `/accounts/${id}`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),
  remove: (baseUrl: string, id: string) =>
    call<{ ok: true }>(baseUrl, `/accounts/${id}`, { method: "DELETE" }),
  setRoute: (baseUrl: string, id: string, body: AccountRoute) =>
    call<OcdAccount>(baseUrl, `/accounts/${id}`, {
      method: "PATCH",
      body: JSON.stringify(body),
    }),
  test: (baseUrl: string, id: string) =>
    call<{ ok: boolean; error?: string; accounts?: TraderAccount[] }>(
      baseUrl,
      `/accounts/${id}/test`,
      { method: "POST" },
    ),
};

export interface OAuthStart {
  url: string;
  redirectUri: string;
  scope: string;
}

export const oauthApi = {
  /** The URL to send the browser to, plus the redirect URI to register. */
  start: (baseUrl: string, account: string) =>
    call<OAuthStart>(baseUrl, `/oauth/ctrader/start?account=${encodeURIComponent(account)}`),
};

export interface NewToken {
  /** 51.8 — written to every `allowedAccounts` entry. */
  mode?: string;
  maxOpenLots?: number;
  maxLossPerDay?: number;
  maxOrdersPerHour?: number;
  label: string;
  scopes: string[];
  maxLots?: number;
  symbols?: string[];
  kind?: string;
  allowedAccounts?: string[];
  rateLimitPerMinute?: number;
  dailyQuota?: number;
}

export const tokensApi = {
  list: (baseUrl: string) => call<OcdToken[]>(baseUrl, "/api-tokens"),
  create: (baseUrl: string, body: NewToken) =>
    call<{ token: string; tokenInfo: OcdToken }>(baseUrl, "/api-tokens", {
      method: "POST",
      body: JSON.stringify(body),
    }),
  revoke: (baseUrl: string, id: string) =>
    call<{ ok: true }>(baseUrl, `/api-tokens/${id}`, { method: "DELETE" }),
};

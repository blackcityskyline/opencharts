/**
 * The owner's trading settings (docs/ROADMAP.md → 44.5).
 *
 * A string-map device pref like the other preferences: the risk budget, its
 * step, the plan in use and whether the bar is on at all. Nothing here is a
 * secret; the account rules still live on the server.
 */

import { safeStorage } from "./safe-storage.ts";
import type { RiskBase, RiskKind } from "./sizing.ts";
import type { TradePlan } from "./trade-plan.ts";

const PREFS_KEY = "oc_trading_prefs";
const PLANS_KEY = "oc_trade_plans";
const CHANGED_EVENT = "oc-trading-prefs-changed";

export interface TradingPrefs {
  /** The risk bar is hidden until the owner turns trading on. */
  enabled: boolean;
  /** Collapsed by the owner: still enabled, only the handle shows. */
  collapsed: boolean;
  riskMode: RiskKind;
  riskValue: number;
  riskBase: RiskBase;
  /** One `+`/`-` press. */
  step: number;
  /** A saved plan name, or "" for none. */
  plan: string;
  /** Show the order table before sending, even for one account. */
  confirm: boolean;
  /** The share a "close half" button takes. */
  partialPct: number;
}

export const DEFAULT_PREFS: TradingPrefs = {
  enabled: false,
  collapsed: false,
  riskMode: "percent",
  riskValue: 1,
  riskBase: "balance",
  step: 0.5,
  plan: "",
  confirm: true,
  partialPct: 50,
};

/** The default step for a risk mode: percent points, currency, or lots. */
export function defaultStep(mode: RiskKind): number {
  if (mode === "percent") return 0.5;
  if (mode === "amount") return 100;
  return 0.01;
}

export function readTradingPrefs(): TradingPrefs {
  const raw = safeStorage.getJSON<Partial<TradingPrefs>>(PREFS_KEY, {});
  const prefs: TradingPrefs = { ...DEFAULT_PREFS, ...(raw && typeof raw === "object" ? raw : {}) };
  if (prefs.riskMode !== "percent" && prefs.riskMode !== "amount" && prefs.riskMode !== "fixedLots") {
    prefs.riskMode = DEFAULT_PREFS.riskMode;
  }
  if (prefs.riskBase !== "balance" && prefs.riskBase !== "equity") {
    prefs.riskBase = DEFAULT_PREFS.riskBase;
  }
  if (!Number.isFinite(prefs.riskValue) || prefs.riskValue < 0) prefs.riskValue = DEFAULT_PREFS.riskValue;
  if (!Number.isFinite(prefs.step) || prefs.step <= 0) prefs.step = defaultStep(prefs.riskMode);
  if (!Number.isFinite(prefs.partialPct) || prefs.partialPct <= 0 || prefs.partialPct > 100) {
    prefs.partialPct = DEFAULT_PREFS.partialPct;
  }
  return prefs;
}

/** The one clamp for a risk value: never below the mode's floor. */
export function clampRisk(value: number, mode: RiskKind): number {
  const floor = mode === "fixedLots" ? 0.01 : 0;
  return Math.max(floor, Math.round(value * 1e6) / 1e6);
}

export function writeTradingPrefs(patch: Partial<TradingPrefs>): TradingPrefs {
  const next = { ...readTradingPrefs(), ...patch };
  safeStorage.setJSON(PREFS_KEY, next);
  if (typeof window !== "undefined") window.dispatchEvent(new Event(CHANGED_EVENT));
  return next;
}

/** Notified after a write; returns the unsubscribe. */
export function onTradingPrefsChange(listener: () => void): () => void {
  if (typeof window === "undefined") return () => undefined;
  window.addEventListener(CHANGED_EVENT, listener);
  return () => window.removeEventListener(CHANGED_EVENT, listener);
}

/** Saved schemes by name (44.9 fills the list; the picker only reads it). */
export function readTradePlans(): Record<string, TradePlan> {
  const raw = safeStorage.getJSON<Record<string, TradePlan>>(PLANS_KEY, {});
  return raw && typeof raw === "object" ? raw : {};
}

export const TRADE_PLANS_KEY = PLANS_KEY;

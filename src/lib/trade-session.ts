/**
 * The one magic-entry session (docs/ROADMAP.md → 44.5, 44.6).
 *
 * The risk bar, the chart overlay and (later) the sender all act on the same
 * staged trade: the bar arms it, the chart sets the prices, the panel shows the
 * result. A tiny observable around the 35.2 reducer keeps that shared without
 * React state living in three places.
 */

import { initialTradeToolState, reduceTradeTool } from "./trade-tool.ts";
import type {
  OrderIntent,
  TradeKind,
  TradeToolConfig,
  TradeToolEvent,
  TradeToolState,
} from "./trade-tool.ts";
import type { SizingRisk } from "./sizing.ts";

const DEFAULT_RISK: SizingRisk = { kind: "percent", value: 1, base: "balance" };

let config: TradeToolConfig | null = null;
let state: TradeToolState = initialTradeToolState(DEFAULT_RISK);
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

export function subscribeTradeSession(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getTradeState(): TradeToolState {
  return state;
}

/** The latest config wins; the chart refreshes it on every tick. */
export function setTradeConfig(next: TradeToolConfig | null): void {
  config = next;
}

export function getTradeConfig(): TradeToolConfig | null {
  return config;
}

/** Feed one event; returns the new state. A no-config session ignores input. */
export function dispatchTrade(event: TradeToolEvent): TradeToolState {
  if (!config) return state;
  state = reduceTradeTool(state, event, config);
  notify();
  return state;
}

/** Arm from the bar or a command; the chart overlay then follows the pointer. */
export function armTrade(kind: TradeKind): void {
  dispatchTrade({ type: "arm", kind });
}

export function cancelTrade(): void {
  if (state.phase === "idle") return;
  dispatchTrade({ type: "escape" });
}

/** The `ready` intent, if any; reading it does not clear it. */
export function tradeIntent(): OrderIntent | null {
  return state.phase === "ready" ? state.intent : null;
}

/** Tests and a new account: back to idle. */
export function resetTradeSession(): void {
  state = initialTradeToolState(state.risk);
  notify();
}

/** What the chart receives from the bar: one way to stage the next click. */
export interface TradeToolHandle {
  dispatch: (event: TradeToolEvent) => void;
}

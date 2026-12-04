import {
  atr,
  bollingerBands,
  ema,
  macd,
  rsi,
  sma,
  stochastic,
  vwap,
} from "../indicators.ts";
import type { IndicatorPlugin } from "./types.ts";

/**
 * Runs an edited `compute` source.
 *
 * The editor keeps the plugin's own `compute.toString()` as the starting point,
 * which calls the helpers below by name, so the common indicators keep working
 * when the text is saved unchanged. The code runs in the page, on the user's
 * own source: there is no sandbox, and the page already trusts its own bundle.
 */

const HELPERS = { sma, ema, rsi, macd, bollingerBands, atr, stochastic, vwap };
const cache = new Map<string, IndicatorPlugin["compute"] | null>();

export function compileSource(source: string): IndicatorPlugin["compute"] | null {
  if (cache.has(source)) return cache.get(source) ?? null;
  let fn: IndicatorPlugin["compute"] | null = null;
  try {
    const factory = new Function(
      ...Object.keys(HELPERS),
      `"use strict"; return (${source});`,
    ) as (...args: unknown[]) => unknown;
    const callable = factory(...Object.values(HELPERS));
    if (typeof callable === "function") fn = callable as IndicatorPlugin["compute"];
  } catch {
    fn = null;
  }
  cache.set(source, fn);
  return fn;
}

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

export interface SourceCheck {
  compute: IndicatorPlugin["compute"] | null;
  /** Parser message when the source does not compile, otherwise null. */
  error: string | null;
}

const cache = new Map<string, SourceCheck>();

/**
 * Compile the text and keep the parser's message, so the editor can show what
 * is wrong instead of silently falling back to the plugin's own compute.
 */
export function validateSource(source: string): SourceCheck {
  const hit = cache.get(source);
  if (hit) return hit;

  let check: SourceCheck;
  try {
    const factory = new Function(
      ...Object.keys(HELPERS),
      `"use strict"; return (${source});`,
    ) as (...args: unknown[]) => unknown;
    const callable = factory(...Object.values(HELPERS));
    check =
      typeof callable === "function"
        ? { compute: callable as IndicatorPlugin["compute"], error: null }
        : { compute: null, error: "The source must evaluate to a function." };
  } catch (error) {
    const message = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    check = { compute: null, error: message };
  }
  cache.set(source, check);
  return check;
}

export function compileSource(source: string): IndicatorPlugin["compute"] | null {
  return validateSource(source).compute;
}

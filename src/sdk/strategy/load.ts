/**
 * Loads a strategy source in the same sandboxed globals as the indicator SDK
 * (`docs/INDICATOR_SDK.md` → Execution model). `strategy({ ... })` is the only
 * top-level call; the source may use `input.*`.
 *
 * The blocked names are a friendly error, not the security boundary: the
 * browser host runs this inside the existing sandbox iframe/Worker, and the
 * server runner of 56.7 runs it behind its own process boundary.
 */

import {
  blocked,
  input,
  resolveInputs,
  SANDBOXED_GLOBALS,
  type InputDeclaration,
  type ScriptInputValue,
} from "../runtime.ts";
import { stripTypeScript } from "../typescript.ts";
import type { StrategyDeclaration } from "./types.ts";

/** The indicator sandbox plus the names a strategy may never reach. */
const STRATEGY_BLOCKED = ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "queueMicrotask", "performance"] as const;
const BLOCKED = [...SANDBOXED_GLOBALS, ...STRATEGY_BLOCKED];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export class StrategyDeclarationError extends Error {}

export function validateStrategy(declaration: unknown): string[] {
  const errors: string[] = [];
  if (!isRecord(declaration)) return ["expected strategy({ ... })"];
  if (typeof declaration.id !== "string" || !declaration.id.trim()) {
    errors.push("id must be a non-empty string");
  }
  if (typeof declaration.name !== "string" || !declaration.name.trim()) {
    errors.push("name must be a non-empty string");
  }
  if (declaration.version !== undefined && typeof declaration.version !== "string") {
    errors.push("version must be a string");
  }
  if (declaration.timeframes !== undefined) {
    if (!Array.isArray(declaration.timeframes) || declaration.timeframes.length === 0) {
      errors.push("timeframes must be a non-empty array");
    } else {
      for (const tf of declaration.timeframes) {
        if (typeof tf !== "string" || !tf.trim()) {
          errors.push("a timeframe must be a string");
        } else if (TIMEFRAME_SECONDS[normalizeTimeframe(tf)] === undefined) {
          errors.push(`unknown timeframe ${tf}`);
        }
      }
    }
  }
  if (declaration.inputs !== undefined && !isRecord(declaration.inputs)) {
    errors.push("inputs must be an object");
  }
  const callbacks = ["init", "onStep", "onBarClose", "onOrderEvent", "onEnd"];
  for (const name of callbacks) {
    if (declaration[name] !== undefined && typeof declaration[name] !== "function") {
      errors.push(`${name} must be a function`);
    }
  }
  if (declaration.onStep === undefined && declaration.onBarClose === undefined) {
    errors.push("a strategy needs onStep or onBarClose");
  }
  return errors;
}

export function loadStrategy(source: string): StrategyDeclaration {
  let loaded: StrategyDeclaration | undefined;
  const strategy = (declaration: StrategyDeclaration) => {
    loaded = declaration;
    return declaration;
  };
  const randomFreeMath = new Proxy(Math, {
    get(target, property) {
      if (property === "random") {
        return () => {
          throw new Error("Math.random is not available; use c.random()");
        };
      }
      return Reflect.get(target, property);
    },
  });
  const stripped = stripTypeScript(source);
  new Function(
    "strategy",
    "input",
    "Math",
    "Date",
    ...BLOCKED,
    `${stripped}\n//# sourceURL=oc-strategy.js`,
  )(
    strategy,
    input,
    randomFreeMath,
    blocked("Date"),
    ...BLOCKED.map(blocked),
  );
  if (!loaded) throw new StrategyDeclarationError("script did not call strategy({ ... })");
  const errors = validateStrategy(loaded);
  if (errors.length > 0) throw new StrategyDeclarationError(errors.join("; "));
  return loaded;
}

export function normalizeTimeframe(value: string): string {
  const upper = value.trim().toUpperCase();
  const aliases: Record<string, string> = {
    M1: "1m", M3: "3m", M5: "5m", M15: "15m", M30: "30m",
    H1: "1h", H2: "2h", H4: "4h", H6: "6h", H12: "12h",
    D1: "1d", W1: "1w", MN1: "1M",
  };
  return aliases[upper] ?? value;
}

/** Seconds per declared timeframe; the step is the finest data. */
export const TIMEFRAME_SECONDS: Record<string, number> = {
  "1m": 60,
  "3m": 180,
  "5m": 300,
  "15m": 900,
  "30m": 1_800,
  "1h": 3_600,
  "2h": 7_200,
  "4h": 14_400,
  "6h": 21_600,
  "12h": 43_200,
  "1d": 86_400,
  "1w": 604_800,
  "1M": 2_592_000,
};

export function timeframeSeconds(value: string): number {
  const seconds = TIMEFRAME_SECONDS[value];
  if (seconds === undefined) throw new Error(`unknown timeframe ${value}`);
  return seconds;
}

/** Resolve `input.*` declarations with the same rules as the indicator SDK. */
export function resolveStrategyInputs(
  declarations: Record<string, InputDeclaration> = {},
  provided: Record<string, ScriptInputValue> = {},
): Record<string, number | boolean | string> {
  return resolveInputs(declarations, provided) as Record<string, number | boolean | string>;
}

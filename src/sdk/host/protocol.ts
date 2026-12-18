/**
 * Host ⇄ sandbox wire format (`docs/EXTENSIBILITY.md` → Browser sandbox).
 *
 * The parent page and the sandboxed iframe share nothing but `postMessage`, so
 * every message is plain data and both ends validate it. The shapes here are the
 * contract; `public/sandbox/host.js` keeps a small copy of the run checks
 * because it cannot import TypeScript.
 */
import type { Candle, ScriptError, ScriptInputValue, ScriptLimits, ScriptResult } from "../runtime";

export const HOST_PROTOCOL = 1;

/** A source file much larger than the ~10 KB of a real indicator. */
export const MAX_SOURCE_LENGTH = 256 * 1024;
export const MAX_CANDLES = 20_000;

export interface RunOptions {
  symbol?: string;
  timeframe?: string;
  tickSize?: number;
  inputs?: Record<string, ScriptInputValue>;
  limits?: Partial<ScriptLimits>;
  live?: boolean;
  forming?: boolean;
}

export interface RunMessage {
  type: "run";
  id: number;
  source: string;
  candles: Candle[];
  options?: RunOptions;
}

export interface ReadyMessage {
  type: "ready";
  protocol: number;
}

export interface ResultMessage {
  type: "result";
  id: number;
  result?: ScriptResult;
  error?: ScriptError;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isCandle(value: unknown): value is Candle {
  if (!isRecord(value)) return false;
  for (const key of ["time", "open", "high", "low", "close"]) {
    if (typeof value[key] !== "number" || !Number.isFinite(value[key])) return false;
  }
  return value.volume === undefined || typeof value.volume === "number";
}

/** Why a message cannot be run, or null when it is valid. */
export function invalidRun(value: unknown): string | null {
  if (!isRecord(value) || value.type !== "run") return "expected a run message";
  if (typeof value.id !== "number" || !Number.isInteger(value.id)) return "id must be an integer";
  if (typeof value.source !== "string" || !value.source.trim()) return "source must be a string";
  if (value.source.length > MAX_SOURCE_LENGTH) return "source is too large";
  if (!Array.isArray(value.candles)) return "candles must be an array";
  if (value.candles.length > MAX_CANDLES) return "too many candles";
  for (let index = 0; index < value.candles.length; index++) {
    if (!isCandle(value.candles[index])) return `candle ${index} is invalid`;
  }
  if (value.options !== undefined && !isRecord(value.options)) return "options must be an object";
  return null;
}

function points(value: unknown, limit: number): boolean {
  return (
    Array.isArray(value) &&
    value.length <= limit &&
    value.every(
      (point) =>
        isRecord(point) &&
        typeof point.time === "number" &&
        (typeof point.value === "number" || point.value === undefined),
    )
  );
}

function objects(value: unknown, limit: number): boolean {
  return Array.isArray(value) && value.length <= limit && value.every(isRecord);
}

function isPlotDeclaration(value: unknown): boolean {
  if (!isRecord(value)) return false;
  if (value.title !== undefined && typeof value.title !== "string") return false;
  if (
    value.kind !== undefined &&
    !["line", "histogram", "columns"].includes(String(value.kind))
  ) {
    return false;
  }
  if (value.color !== undefined && typeof value.color !== "string") return false;
  if (
    value.width !== undefined &&
    (typeof value.width !== "number" || !Number.isFinite(value.width))
  ) {
    return false;
  }
  if (value.lineStyle !== undefined && typeof value.lineStyle !== "string") return false;
  return true;
}

/** The result the parent accepts from the sandbox, capped to the same limits. */
export function isScriptResult(value: unknown): value is ScriptResult {
  if (!isRecord(value)) return false;
  if (typeof value.ok !== "boolean") return false;
  if (!isRecord(value.plots)) return false;
  if (value.plotDeclarations !== undefined) {
    if (
      !isRecord(value.plotDeclarations) ||
      !Object.values(value.plotDeclarations).every(isPlotDeclaration)
    ) {
      return false;
    }
  }
  for (const list of Object.values(value.plots)) {
    if (!points(list, MAX_CANDLES)) return false;
  }
  if (!objects(value.hlines, 1000) || !objects(value.markers, 2000)) return false;
  if (!objects(value.boxes, 500) || !objects(value.lines, 500) || !objects(value.labels, 500)) {
    return false;
  }
  if (!Array.isArray(value.bg) || value.bg.length > MAX_CANDLES) return false;
  if (!objects(value.alerts, 1000) || !Array.isArray(value.logs) || !Array.isArray(value.warnings)) {
    return false;
  }
  return (
    value.error === undefined ||
    (isRecord(value.error) && typeof value.error.message === "string")
  );
}

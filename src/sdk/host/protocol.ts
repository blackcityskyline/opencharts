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

const MAX_PLOTS = 32;
const MAX_LOGS = 200;
const MAX_WARNINGS = 21;

function finite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function optionalString(value: unknown): boolean {
  return value === undefined || typeof value === "string";
}

function optionalFinite(value: unknown): boolean {
  return value === undefined || finite(value);
}

function optionalBoolean(value: unknown): boolean {
  return value === undefined || typeof value === "boolean";
}

function points(value: unknown, limit: number): boolean {
  return (
    Array.isArray(value) &&
    value.length <= limit &&
    value.every(
      (point) =>
        isRecord(point) &&
        finite(point.time) &&
        finite(point.value) &&
        optionalString(point.color),
    )
  );
}

function objects(value: unknown, limit: number, check: (item: Record<string, unknown>) => boolean): boolean {
  return Array.isArray(value) && value.length <= limit && value.every((item) => isRecord(item) && check(item));
}

function stringList(value: unknown, limit: number): boolean {
  return (
    Array.isArray(value) &&
    value.length <= limit &&
    value.every((item) => typeof item === "string" && item.length <= 200)
  );
}

function isHLine(value: Record<string, unknown>): boolean {
  return (
    finite(value.price) &&
    optionalString(value.color) &&
    optionalString(value.title) &&
    optionalString(value.lineStyle)
  );
}

function isMarker(value: Record<string, unknown>): boolean {
  return (
    finite(value.time) &&
    typeof value.shape === "string" &&
    typeof value.position === "string" &&
    optionalString(value.color) &&
    optionalString(value.text) &&
    optionalFinite(value.size)
  );
}

function isBox(value: Record<string, unknown>): boolean {
  return (
    optionalString(value.id) &&
    finite(value.time1) &&
    finite(value.price1) &&
    finite(value.time2) &&
    finite(value.price2) &&
    optionalString(value.color) &&
    optionalString(value.borderColor) &&
    optionalString(value.text) &&
    optionalBoolean(value.extendRight)
  );
}

function isLine(value: Record<string, unknown>): boolean {
  return (
    optionalString(value.id) &&
    finite(value.time1) &&
    finite(value.price1) &&
    finite(value.time2) &&
    finite(value.price2) &&
    optionalString(value.color) &&
    optionalFinite(value.width) &&
    optionalString(value.lineStyle) &&
    optionalBoolean(value.extendRight)
  );
}

function isLabel(value: Record<string, unknown>): boolean {
  return (
    optionalString(value.id) &&
    finite(value.time) &&
    finite(value.price) &&
    typeof value.text === "string" &&
    optionalString(value.color) &&
    optionalString(value.position)
  );
}

function isAlert(value: Record<string, unknown>): boolean {
  return (
    typeof value.key === "string" &&
    typeof value.message === "string" &&
    finite(value.time) &&
    finite(value.bar)
  );
}

function backgrounds(value: unknown): boolean {
  return (
    Array.isArray(value) &&
    value.length <= MAX_CANDLES &&
    value.every(
      (entry) =>
        Array.isArray(entry) &&
        entry.length === 2 &&
        finite(entry[0]) &&
        typeof entry[1] === "string",
    )
  );
}

function isInputDeclaration(value: unknown): boolean {
  if (!isRecord(value)) return false;
  if (!["int", "float", "bool", "string", "color", "timeframe", "source"].includes(String(value.kind))) {
    return false;
  }
  const def = value.def;
  if (!(typeof def === "string" || typeof def === "boolean" || finite(def))) return false;
  if (!isRecord(value.opts)) return false;
  const opts = value.opts;
  if (!optionalFinite(opts.min) || !optionalFinite(opts.max) || !optionalFinite(opts.step)) return false;
  if (
    !optionalString(opts.label) ||
    !optionalString(opts.title) ||
    !optionalString(opts.group)
  ) {
    return false;
  }
  if (opts.options !== undefined) {
    if (
      !Array.isArray(opts.options) ||
      opts.options.length > 64 ||
      !opts.options.every((item) => typeof item === "string" && item.length <= 200)
    ) {
      return false;
    }
  }
  return true;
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
  const plotKeys = Object.keys(value.plots);
  if (plotKeys.length > MAX_PLOTS) return false;
  if (value.plotDeclarations !== undefined) {
    if (
      !isRecord(value.plotDeclarations) ||
      Object.keys(value.plotDeclarations).length > MAX_PLOTS ||
      !Object.values(value.plotDeclarations).every(isPlotDeclaration)
    ) {
      return false;
    }
  }
  if (value.inputDeclarations !== undefined) {
    if (
      !isRecord(value.inputDeclarations) ||
      Object.keys(value.inputDeclarations).length > 64 ||
      !Object.values(value.inputDeclarations).every(isInputDeclaration)
    ) {
      return false;
    }
  }
  for (const key of plotKeys) {
    if (!points(value.plots[key], MAX_CANDLES)) return false;
  }
  if (!objects(value.hlines, 1000, isHLine) || !objects(value.markers, 2000, isMarker)) {
    return false;
  }
  if (
    !objects(value.boxes, 500, isBox) ||
    !objects(value.lines, 500, isLine) ||
    !objects(value.labels, 500, isLabel)
  ) {
    return false;
  }
  if (!backgrounds(value.bg)) return false;
  if (!objects(value.alerts, 1000, isAlert)) return false;
  if (!stringList(value.logs, MAX_LOGS) || !stringList(value.warnings, MAX_WARNINGS)) return false;
  if (value.error !== undefined) {
    if (
      !isRecord(value.error) ||
      !["compile", "runtime", "limit", "host"].includes(String(value.error.kind)) ||
      typeof value.error.message !== "string" ||
      !optionalFinite(value.error.bar) ||
      !optionalFinite(value.error.line) ||
      !optionalFinite(value.error.column)
    ) {
      return false;
    }
  }
  return true;
}

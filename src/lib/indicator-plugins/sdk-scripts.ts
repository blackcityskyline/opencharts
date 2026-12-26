import type { ScriptHost } from "../../sdk/host/client";
import type { RunOptions } from "../../sdk/host/protocol";
import {
  SDK_API_VERSION,
  TIMEFRAME_MS,
  type Candle,
  type InputDeclaration,
  type PlotDeclaration,
  type ScriptError,
  type ScriptInputValue,
  type ScriptResult,
} from "../../sdk/runtime";
import { userData } from "../user-data.ts";
import type {
  DrawingsSpec,
  IndicatorContext,
  IndicatorOutput,
  IndicatorPlugin,
  LineStyleName,
  MarkerSpec,
  ObjectOverrides,
  ParamSpec,
  SeriesSpec,
  StyleSpec,
} from "./types.ts";

/**
 * Indicator scripts as plugins (docs/ROADMAP.md 30.9, docs/INDICATOR_SDK.md).
 *
 * `compute` is synchronous while the runner lives in a sandbox Worker, so the
 * cache is the seam: `compute` asks for the result of (source, candles, inputs)
 * and starts a run when that key is missing. The finished result lands in the
 * cache and bumps a version the renderer subscribes to, which pushes the data
 * and — when the shape changed — rebuilds the series.
 *
 * A failing script is never an exception here: the error is kept next to the
 * instance, the legend shows a chip, and the other indicators keep rendering.
 */

export const SDK_SCRIPT_ID = "SDK_SCRIPT";

const PALETTE = ["#8b5cf6", "#22d3ee", "#f59e0b", "#34d399", "#f472b6", "#a3e635"];
const SOURCES = ["open", "high", "low", "close", "hl2", "hlc3", "ohlc4", "volume"];
const TIMEFRAMES = Object.keys(TIMEFRAME_MS);

/** Declarations the sandbox returned, enough to render a script's settings. */
export interface ScriptMeta {
  inputs: Record<string, InputDeclaration>;
  plots: Record<string, PlotDeclaration>;
}

const metaBySource = new Map<string, ScriptMeta>();
const metaPending = new Set<string>();
/** Runs kept in memory; old candle keys are dropped, newest first. */
const CACHE_LIMIT = 24;

export type ScriptExecutor = (
  source: string,
  candles: Candle[],
  options?: RunOptions,
) => Promise<ScriptResult> | ScriptResult;

interface Run {
  result: ScriptResult;
  /** Structure-relevant summary: plot keys when ok, error kind otherwise. */
  signature: string;
}

interface Entry {
  key: string;
  /** Structure summary of the last finished run; "" while the first is in flight. */
  signature: string;
  result?: ScriptResult;
  error?: ScriptError;
  running: boolean;
  candles: Candle[];
}

const entries = new Map<string, Entry>();
const runs = new Map<string, Run>();
const listeners = new Set<() => void>();

let version = 0;
let executor: ScriptExecutor | null = null;
let host: ScriptHost | null = null;
let hostLoading: Promise<ScriptHost> | null = null;

/** Test seam: run in-process instead of in the sandbox. `null` restores the host. */
export function setScriptExecutor(next: ScriptExecutor | null): void {
  executor = next;
}

/** Notified on every finished run, so the renderer can push new values. */
export function subscribeScripts(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Monotonic counter the renderer puts in its effect deps. */
export function scriptsVersion(): number {
  return version;
}

function notify(): void {
  version += 1;
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch (error) {
      console.error("[sdk] script listener threw", error);
    }
  }
}

/** Same source, same inputs, same last bar → same result. */
function runKey(source: string, candles: Candle[], inputs: Record<string, ScriptInputValue>): string {
  const last = candles.at(-1);
  const ordered = Object.keys(inputs)
    .sort()
    .map((key) => [key, inputs[key]]);
  return `${SDK_API_VERSION}:${candles.length}:${last?.time ?? 0}:${last?.close ?? 0}:${JSON.stringify(ordered)}:${source}`;
}

function signatureOf(result: ScriptResult): string {
  return result.ok
    ? `ok:${Object.keys(result.plots).sort().join(",")}`
    : `error:${result.error?.kind ?? "runtime"}`;
}

/** What the renderer keys its series on; changes only when the shape does. */
export function scriptSignature(uid: string): string {
  return entries.get(uid)?.signature ?? "";
}

/** The error a chip shows, if the instance's last run failed. */
export function scriptError(uid: string): ScriptError | null {
  const entry = entries.get(uid);
  if (entry?.error) return entry.error;
  const result = entry?.result;
  if (result && !result.ok) return result.error ?? { kind: "runtime", message: "the script failed" };
  return null;
}

/** Candles of the last run, so the editor can run the source over real data. */
export function scriptCandles(uid: string): Candle[] {
  return entries.get(uid)?.candles ?? [];
}

/** Loaded on the first script run: a chart without scripts never pays for it (47.1). */
function sandbox(): Promise<ScriptHost> {
  if (host) return Promise.resolve(host);
  hostLoading ??= import("../../sdk/host/client").then(({ createScriptHost }) => {
    host = createScriptHost();
    return host;
  });
  return hostLoading;
}

async function runOnce(
  source: string,
  candles: Candle[],
  options: RunOptions,
): Promise<ScriptResult> {
  if (executor) return Promise.resolve(executor(source, candles, options));
  return (await sandbox()).run(source, candles, options);
}

/** Runs the source right now and ignores the cache; the editor's Run button. */
export function runScript(
  source: string,
  candles: Candle[],
  inputs: Record<string, ScriptInputValue> = {},
): Promise<ScriptResult> {
  return runOnce(source, candles, { inputs }).catch((error: unknown) => ({
    ok: false,
    plots: {},
    hlines: [],
    markers: [],
    bg: [],
    boxes: [],
    lines: [],
    labels: [],
    alerts: [],
    logs: [],
    warnings: [],
    error: toScriptError(error),
  }));
}

/** The sandbox throws its own error class; match it without importing the class. */
function isSandboxError(
  error: unknown,
): error is {
  kind: ScriptError["kind"];
  message: string;
  bar?: number;
  line?: number;
  column?: number;
  name: string;
} {
  if (typeof error !== "object" || error === null) return false;
  const candidate = error as { name?: unknown; message?: unknown; kind?: unknown };
  return (
    candidate.name === "ScriptSandboxError" &&
    typeof candidate.message === "string" &&
    typeof candidate.kind === "string"
  );
}

function toScriptError(error: unknown): ScriptError {
  if (isSandboxError(error)) {
    return {
      kind: error.kind,
      message: error.message,
      ...(error.bar === undefined ? {} : { bar: error.bar }),
      ...(error.line === undefined ? {} : { line: error.line }),
      ...(error.column === undefined ? {} : { column: error.column }),
    };
  }
  return {
    kind: "host",
    message: error instanceof Error ? error.message : String(error),
  };
}

function rememberMeta(source: string, result: ScriptResult | undefined): void {
  if (!result?.ok) return;
  metaBySource.set(source, {
    inputs: result.inputDeclarations ?? {},
    plots: result.plotDeclarations ?? {},
  });
}

/** Declarations for a source, once a run has returned them. */
export function scriptMeta(source: string): ScriptMeta | undefined {
  return metaBySource.get(source);
}

/** Starts a metadata-only run (no candles) so the settings form can render. */
export function requestScriptMeta(source: string): void {
  if (!source.trim() || metaBySource.has(source) || metaPending.has(source)) return;
  metaPending.add(source);
  void runScript(source, [])
    .then((result) => {
      metaPending.delete(source);
      rememberMeta(source, result);
      notify();
    })
    .catch(() => {
      metaPending.delete(source);
    });
}

function remember(key: string, run: Run): void {
  runs.delete(key);
  runs.set(key, run);
  while (runs.size > CACHE_LIMIT) {
    const oldest = runs.keys().next().value;
    if (oldest === undefined) break;
    runs.delete(oldest);
  }
}

/**
 * The result for this uid at these candles, starting a run when there is none.
 * Returns the previous result while the new one is in flight, so the chart
 * keeps its lines instead of blinking empty on every tick.
 */
function resultFor(
  uid: string,
  source: string,
  candles: Candle[],
  inputs: Record<string, ScriptInputValue>,
): ScriptResult | undefined {
  const key = runKey(source, candles, inputs);
  const previous = entries.get(uid);
  if (previous?.key === key) return previous.result;

  const cached = runs.get(key);
  if (cached) {
    rememberMeta(source, cached.result);
    entries.set(uid, {
      key,
      signature: cached.signature,
      result: cached.result,
      error: cached.result.ok ? undefined : cached.result.error,
      running: false,
      candles,
    });
    return cached.result;
  }

  if (!previous?.running) {
    entries.set(uid, {
      key,
      signature: previous?.signature ?? "",
      result: previous?.result,
      running: true,
      candles,
    });
    void runScript(source, candles, inputs).then((result) => {
      const signature = signatureOf(result);
      remember(key, { result, signature });
      rememberMeta(source, result);
      const current = entries.get(uid);
      // Only the newest request may publish; an older run resolved late.
      if (!current || current.key !== key) return;
      entries.set(uid, {
        key,
        signature,
        result,
        error: result.ok ? undefined : result.error,
        running: false,
        candles,
      });
      notify();
    });
  }
  return previous?.result;
}

const LINE_STYLES = new Set<LineStyleName>(["solid", "dotted", "dashed"]);
const SHAPES = new Set<MarkerSpec["shape"]>(["circle", "arrowUp", "arrowDown", "square"]);

function lineStyle(value: string | undefined): LineStyleName | undefined {
  return value && LINE_STYLES.has(value as LineStyleName) ? (value as LineStyleName) : undefined;
}

/** What the drawings primitive paints: zones, trend lines, labels, bands. */
export function toDrawings(result: ScriptResult, overrides?: ObjectOverrides): DrawingsSpec {
  const overrideFor = (id: string | undefined) => (id ? overrides?.[id] : undefined);
  const boxes = (result.boxes ?? []).flatMap((box) => {
    const override = overrideFor(box.id);
    if (override?.hidden) return [];
    return [
      {
        ...(box.id ? { id: box.id } : {}),
        time1: box.time1,
        time2: box.time2,
        price1: box.price1,
        price2: box.price2,
        color: override?.color ?? box.color,
        borderColor: override?.color ?? box.borderColor,
        extendRight: box.extendRight,
        text: box.text,
      },
    ];
  });
  const lines = (result.lines ?? []).flatMap((line) => {
    const override = overrideFor(line.id);
    if (override?.hidden) return [];
    return [
      {
        ...(line.id ? { id: line.id } : {}),
        time1: line.time1,
        time2: line.time2,
        price1: line.price1,
        price2: line.price2,
        color: override?.color ?? line.color,
        width: line.width,
        lineStyle: lineStyle(line.lineStyle),
        extendRight: line.extendRight,
      },
    ];
  });
  const labels = (result.labels ?? []).flatMap((label) => {
    const override = overrideFor(label.id);
    if (override?.hidden) return [];
    return [
      {
        ...(label.id ? { id: label.id } : {}),
        time: label.time,
        price: label.price,
        text: label.text,
        color: override?.color ?? label.color,
      },
    ];
  });
  return {
    boxes,
    lines,
    labels,
    bg: (result.bg ?? []).map(([time, color]) => ({ time, color })),
  };
}

/** `ScriptResult` → what the renderer draws. */
function toOutput(result: ScriptResult | undefined, objects?: ObjectOverrides): IndicatorOutput {
  if (!result?.ok) return { series: [] };

  const declarations: Record<string, PlotDeclaration> = result.plotDeclarations ?? {};
  const series: SeriesSpec[] = Object.entries(result.plots).map(([key, points], index) => {
    const declaration = declarations[key] ?? {};
    const pointColor = points.find((point) => point.color)?.color;
    const color = declaration.color ?? pointColor ?? PALETTE[index % PALETTE.length]!;
    const kind =
      declaration.kind === "histogram" || declaration.kind === "columns" ? "histogram" : "line";
    const width =
      typeof declaration.width === "number" && Number.isFinite(declaration.width)
        ? Math.min(4, Math.max(1, Math.round(declaration.width)))
        : undefined;
    const style = lineStyle(declaration.lineStyle);
    return {
      key,
      kind,
      scale: "right",
      color,
      ...(width === undefined ? {} : { lineWidth: width }),
      ...(style === undefined ? {} : { lineStyle: style }),
      points: points.map((point) => ({
        time: point.time,
        value: point.value,
        ...(point.color ? { color: point.color } : {}),
      })),
    };
  });

  const levels = result.hlines.map((line) => ({
    price: line.price,
    color: line.color ?? PALETTE[0]!,
    title: line.title,
    lineStyle: lineStyle(line.lineStyle),
  }));

  const markers: MarkerSpec[] = result.markers.map((marker) => ({
    time: marker.time,
    position: marker.position === "aboveBar" ? "aboveBar" : "belowBar",
    shape: SHAPES.has(marker.shape as MarkerSpec["shape"])
      ? (marker.shape as MarkerSpec["shape"])
      : "circle",
    color: marker.color ?? PALETTE[0]!,
    text: marker.text,
    size: marker.size,
  }));

  return { series, levels, markers, drawings: toDrawings(result, objects) };
}

function toCandles(candles: readonly Candle[]): Candle[] {
  return candles.map((candle) => ({
    time: candle.time,
    open: candle.open,
    high: candle.high,
    low: candle.low,
    close: candle.close,
    volume: candle.volume,
  }));
}

/** The plugin's `compute`: the sandbox runs the script, the cache hands it back. */
export function scriptOutput(
  uid: string,
  source: string,
  candles: readonly Candle[],
  inputs: Record<string, ScriptInputValue>,
  objects?: ObjectOverrides,
): IndicatorOutput {
  if (!source.trim()) return { series: [] };
  const bars = toCandles(candles);
  return toOutput(resultFor(uid, source, bars, inputs), objects);
}

/** Param specs generated from the script's declared inputs. */
export function scriptParamSpecs(meta: ScriptMeta | undefined): ParamSpec[] {
  if (!meta) return [];
  return Object.entries(meta.inputs).map(([key, declaration]) => {
    const opts = declaration.opts ?? {};
    const base = {
      key,
      label: opts.title ?? opts.label ?? key,
      ...(opts.group ? { group: opts.group } : {}),
    };
    switch (declaration.kind) {
      case "int":
      case "float":
        return {
          ...base,
          kind: "number" as const,
          default: typeof declaration.def === "number" ? declaration.def : 0,
          ...(opts.min === undefined ? {} : { min: opts.min }),
          ...(opts.max === undefined ? {} : { max: opts.max }),
          ...(opts.step === undefined ? {} : { step: opts.step }),
        };
      case "bool":
        return {
          ...base,
          kind: "boolean" as const,
          default: typeof declaration.def === "boolean" ? declaration.def : Boolean(declaration.def),
        };
      case "color":
        return {
          ...base,
          kind: "color" as const,
          default: typeof declaration.def === "string" ? declaration.def : PALETTE[0]!,
        };
      case "string":
        if (opts.options?.length) {
          return {
            ...base,
            kind: "select" as const,
            default: typeof declaration.def === "string" ? declaration.def : opts.options[0]!,
            options: opts.options.map((value) => ({ value, label: value })),
          };
        }
        return {
          ...base,
          kind: "string" as const,
          default: typeof declaration.def === "string" ? declaration.def : "",
        };
      case "source":
        return {
          ...base,
          kind: "source" as const,
          default: typeof declaration.def === "string" ? declaration.def : "close",
          options: SOURCES.map((value) => ({ value, label: value })),
        };
      case "timeframe":
        return {
          ...base,
          kind: "timeframe" as const,
          default: typeof declaration.def === "string" ? declaration.def : "1h",
          options: TIMEFRAMES.map((value) => ({ value, label: value })),
        };
    }
  });
}

/** Style controls for every plot the script declared, plus shared look controls. */
export function scriptStyleSpecs(meta: ScriptMeta | undefined): StyleSpec[] {
  const specs: StyleSpec[] = [
    { target: "levels", kind: "color", label: "Level colour", default: PALETTE[0]! },
    { target: "markers", kind: "color", label: "Marker colour", default: PALETTE[0]! },
  ];
  if (!meta) return specs;
  Object.entries(meta.plots).forEach(([key, declaration], index) => {
    const label = declaration.title ?? key;
    const color = declaration.color ?? PALETTE[index % PALETTE.length]!;
    const width =
      typeof declaration.width === "number" && Number.isFinite(declaration.width)
        ? Math.min(4, Math.max(1, Math.round(declaration.width)))
        : 1;
    specs.push(
      { target: "series", series: key, kind: "color", label: `${label} colour`, default: color },
      { target: "series", series: key, kind: "width", label: `${label} width`, default: width },
      { target: "series", series: key, kind: "visible", label: `${label} visible`, default: 1 },
    );
  });
  return specs;
}

/** Style keys belonging to the last successful run, for pruning stale overrides. */
export function scriptAllowedStyleKeys(uid: string): Set<string> | undefined {
  const result = entries.get(uid)?.result;
  if (!result?.ok) return undefined;
  const allowed = new Set<string>(["levels::color", "markers::color"]);
  const plots = new Set([
    ...Object.keys(result.plots),
    ...Object.keys(result.plotDeclarations ?? {}),
  ]);
  for (const key of plots) {
    allowed.add(`series:${key}:color`);
    allowed.add(`series:${key}:width`);
    allowed.add(`series:${key}:lineStyle`);
    allowed.add(`series:${key}:visible`);
  }
  return allowed;
}

export interface ScriptObjectInfo {
  id: string;
  kind: "box" | "line" | "label";
  color?: string;
}

/** Drawings the last successful run emitted, for the hand-edit controls. */
export function scriptObjects(uid: string): ScriptObjectInfo[] {
  const result = entries.get(uid)?.result;
  if (!result?.ok) return [];
  const out: ScriptObjectInfo[] = [];
  for (const box of result.boxes) {
    if (box.id) out.push({ id: box.id, kind: "box", ...(box.color ? { color: box.color } : {}) });
  }
  for (const line of result.lines) {
    if (line.id) out.push({ id: line.id, kind: "line", ...(line.color ? { color: line.color } : {}) });
  }
  for (const label of result.labels) {
    if (label.id) out.push({ id: label.id, kind: "label", ...(label.color ? { color: label.color } : {}) });
  }
  return out;
}

/** Drawing ids the last successful run still emits, for pruning object edits. */
export function scriptAllowedObjectIds(uid: string): Set<string> | undefined {
  const result = entries.get(uid)?.result;
  if (!result?.ok) return undefined;
  return new Set(scriptObjects(uid).map((item) => item.id));
}

export const SDK_SCRIPT_PLUGIN: IndicatorPlugin = {
  id: SDK_SCRIPT_ID,
  label: "Script",
  // Scripts draw on the price pane by default; the editor moves a
  // non-overlay declaration to a panel, and the menu can move it any time.
  pane: "overlay",
  color: PALETTE[0]!,
  // Inputs are declared by the source and rendered from the sandbox result.
  params: [],
  // Plot colours come from the script's `plots` declaration; these two cover
  // what it does not declare. Both only bite when the user changes them.
  style: [
    { target: "levels", kind: "color", label: "Level colour", default: PALETTE[0]! },
    { target: "markers", kind: "color", label: "Marker colour", default: PALETTE[0]! },
  ],
  compute(candles, params, ctx: IndicatorContext) {
    return scriptOutput(
      ctx.uid ?? "",
      ctx.source ?? "",
      candles,
      params as Record<string, ScriptInputValue>,
      ctx.objects,
    );
  },
};

/** Scripts saved in `oc_scripts` (revision-safe through the user-data driver). */
export const SCRIPTS_KEY = "oc_scripts";
const LEGACY_REVISIONS_KEY = "oc_indicator_source_revisions";

export interface ScriptVersion {
  number: number;
  source: string;
  author: string;
  /** Epoch ms the version was saved (0 for scripts written before history). */
  at: number;
  message?: string;
  parent?: number | null;
  /** Optional human tag, kept by pruning on the server and shown in history. */
  label?: string;
  /** SHA-256 of `source`, so exported files can verify history. */
  sha256?: string;
}

export interface StoredScript {
  id: string;
  name: string;
  source: string;
  versions?: ScriptVersion[];
  /** Version number charts and alerts run; absent means `source` / native. */
  appliedVersion?: number;
  /** Optional message for the next version saved through `saveScript`. */
  message?: string;
}

/** Stable id for the edited-source script of a built-in indicator. */
export function builtinScriptId(type: string): string {
  return `builtin:${type}`;
}

/**
 * The source a placed instance actually runs, if it is a script: an SDK
 * script runs its applied version, and a built-in runs its applied source when
 * one is stored, otherwise a legacy inline source until the native plugin
 * takes over. Mirrors the chart path so the settings form edits the live one.
 */
export function scriptInstanceSource(instance: {
  uid: string;
  type: string;
  source?: string;
}): string | undefined {
  const id = instance.type === SDK_SCRIPT_ID ? instance.uid : builtinScriptId(instance.type);
  const applied = scriptAppliedSource(id);
  if (applied !== undefined) return applied;
  if (instance.type !== SDK_SCRIPT_ID) {
    if (scriptExists(id)) return undefined;
    if (instance.source !== undefined && !/\bindicator\s*\(/.test(instance.source)) {
      return undefined;
    }
  } else if (scriptAppliedVersion(id) !== null) {
    return undefined;
  }
  return instance.source;
}

const SHA256_K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

function sha256Hex(text: string): string {
  const bytes: number[] = [];
  for (let index = 0; index < text.length; index += 1) {
    let code = text.charCodeAt(index);
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    else if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
      const low = text.charCodeAt(++index);
      code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
      bytes.push(0xf0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    } else {
      bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    }
  }
  const length = bytes.length * 8;
  bytes.push(0x80);
  while (bytes.length % 64 !== 56) bytes.push(0);
  for (let shift = 56; shift >= 0; shift -= 8) bytes.push(shift >= 32 ? 0 : (length >>> shift) & 255);
  const hash = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
  const rotr = (value: number, count: number) => (value >>> count) | (value << (32 - count));
  for (let offset = 0; offset < bytes.length; offset += 64) {
    const words = new Array<number>(64).fill(0);
    for (let index = 0; index < 16; index += 1) {
      const at = offset + index * 4;
      words[index] =
        ((bytes[at]! << 24) | (bytes[at + 1]! << 16) | (bytes[at + 2]! << 8) | bytes[at + 3]!) >>> 0;
    }
    for (let index = 16; index < 64; index += 1) {
      const w15 = words[index - 15]!;
      const w2 = words[index - 2]!;
      const s0 = (rotr(w15, 7) ^ rotr(w15, 18) ^ (w15 >>> 3)) >>> 0;
      const s1 = (rotr(w2, 17) ^ rotr(w2, 19) ^ (w2 >>> 10)) >>> 0;
      words[index] = (words[index - 16]! + s0 + words[index - 7]! + s1) >>> 0;
    }
    let [a, b, c, d, e, f, g, h] = hash as [number, number, number, number, number, number, number, number];
    for (let index = 0; index < 64; index += 1) {
      const s1 = (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) >>> 0;
      const ch = ((e & f) ^ (~e & g)) >>> 0;
      const temp1 = (h + s1 + ch + SHA256_K[index]! + words[index]!) >>> 0;
      const s0 = (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) >>> 0;
      const maj = ((a & b) ^ (a & c) ^ (b & c)) >>> 0;
      const temp2 = (s0 + maj) >>> 0;
      h = g; g = f; f = e; e = (d + temp1) >>> 0;
      d = c; c = b; b = a; a = (temp1 + temp2) >>> 0;
    }
    hash[0] = (hash[0]! + a) >>> 0;
    hash[1] = (hash[1]! + b) >>> 0;
    hash[2] = (hash[2]! + c) >>> 0;
    hash[3] = (hash[3]! + d) >>> 0;
    hash[4] = (hash[4]! + e) >>> 0;
    hash[5] = (hash[5]! + f) >>> 0;
    hash[6] = (hash[6]! + g) >>> 0;
    hash[7] = (hash[7]! + h) >>> 0;
  }
  return hash.map((word) => word.toString(16).padStart(8, "0")).join("");
}

export const SCRIPT_FILE_FORMAT = "opencharts-script";
export const SCRIPT_FILE_VERSION = 1;

export type ScriptFileResult =
  | { ok: true; script: StoredScript }
  | { ok: false; error: string };

/** One script and all its versions as a formatted file; never includes apply state. */
export function exportScriptFile(script: StoredScript): string {
  const versions = (script.versions ?? [])
    .slice()
    .sort((a, b) => a.number - b.number)
    .map((version) => ({
      number: version.number,
      source: version.source,
      author: version.author,
      at: version.at,
      ...(version.message ? { message: version.message } : {}),
      parent: version.parent ?? null,
      ...(version.label ? { label: version.label } : {}),
      sha256: sha256Hex(version.source),
    }));
  return JSON.stringify(
    {
      format: SCRIPT_FILE_FORMAT,
      formatVersion: SCRIPT_FILE_VERSION,
      id: script.id,
      name: script.name,
      source: script.source,
      versions,
      exportedAt: Date.now(),
    },
    null,
    2,
  );
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Parse and validate an import file; the result is a draft and never applied. */
export function parseScriptFile(raw: string): ScriptFileResult {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { ok: false, error: "not a script file: invalid JSON" };
  }
  if (!isRecord(parsed)) return { ok: false, error: "not a script file: expected an object" };
  if (parsed.format !== SCRIPT_FILE_FORMAT) {
    return { ok: false, error: "not a script file: unknown format" };
  }
  if (parsed.formatVersion !== SCRIPT_FILE_VERSION) {
    return { ok: false, error: `unsupported script file version: ${String(parsed.formatVersion)}` };
  }
  if (typeof parsed.id !== "string" || !parsed.id.trim()) {
    return { ok: false, error: "invalid script file: missing id" };
  }
  if (typeof parsed.name !== "string" || !parsed.name.trim()) {
    return { ok: false, error: "invalid script file: missing name" };
  }
  if (typeof parsed.source !== "string" || !parsed.source.trim()) {
    return { ok: false, error: "invalid script file: missing source" };
  }
  if (!Array.isArray(parsed.versions) || parsed.versions.length === 0) {
    return { ok: false, error: "invalid script file: no versions" };
  }
  const versions: ScriptVersion[] = [];
  const numbers = new Set<number>();
  for (const item of parsed.versions) {
    if (!isRecord(item)) return { ok: false, error: "invalid script file: malformed version" };
    if (
      typeof item.number !== "number" ||
      !Number.isInteger(item.number) ||
      item.number <= 0 ||
      numbers.has(item.number)
    ) {
      return { ok: false, error: "invalid script file: invalid version number" };
    }
    if (typeof item.source !== "string") return { ok: false, error: "invalid script file: missing version source" };
    if (typeof item.author !== "string" || !item.author) {
      return { ok: false, error: "invalid script file: missing version author" };
    }
    if (typeof item.at !== "number" || !Number.isFinite(item.at)) {
      return { ok: false, error: "invalid script file: invalid version time" };
    }
    if (typeof item.sha256 !== "string" || !/^[0-9a-f]{64}$/.test(item.sha256)) {
      return { ok: false, error: "invalid script file: missing version hash" };
    }
    if (item.sha256 !== sha256Hex(item.source)) {
      return { ok: false, error: `invalid script file: hash mismatch for version ${item.number}` };
    }
    if (
      item.parent !== undefined &&
      item.parent !== null &&
      (typeof item.parent !== "number" || !Number.isInteger(item.parent))
    ) {
      return { ok: false, error: "invalid script file: invalid parent version" };
    }
    if (item.message !== undefined && typeof item.message !== "string") {
      return { ok: false, error: "invalid script file: invalid version message" };
    }
    if (item.label !== undefined && typeof item.label !== "string") {
      return { ok: false, error: "invalid script file: invalid version label" };
    }
    numbers.add(item.number);
    versions.push({
      number: item.number,
      source: item.source,
      author: "import",
      at: item.at,
      ...(item.message ? { message: item.message } : {}),
      parent: typeof item.parent === "number" ? item.parent : null,
      ...(item.label ? { label: item.label } : {}),
      sha256: item.sha256,
    });
  }
  versions.sort((a, b) => a.number - b.number);
  if (versions.at(-1)?.source !== parsed.source) {
    return { ok: false, error: "invalid script file: source does not match latest version" };
  }
  return {
    ok: true,
    script: {
      id: parsed.id,
      name: parsed.name,
      source: parsed.source,
      versions,
    },
  };
}

/** Persist an imported script as a new draft; never sets an applied pointer. */
export function saveImportedScript(script: StoredScript): StoredScript[] {
  const all = readScripts();
  const imported: StoredScript = {
    id: script.id,
    name: script.name,
    source: script.source,
    versions: normalizeVersions(script.versions).map((version) => ({
      ...version,
      author: "import",
      sha256: version.sha256 ?? sha256Hex(version.source),
    })),
  };
  const next = all.filter((item) => item.id !== imported.id);
  next.push(imported);
  writeRawScripts(next);
  notify();
  return next;
}

function isVersion(value: unknown): value is ScriptVersion {
  if (typeof value !== "object" || value === null) return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.number === "number" &&
    Number.isInteger(record.number) &&
    record.number > 0 &&
    typeof record.source === "string" &&
    typeof record.author === "string" &&
    (record.sha256 === undefined || typeof record.sha256 === "string")
  );
}

function normalizeVersions(raw: unknown): ScriptVersion[] {
  const parsed = Array.isArray(raw) ? raw.filter(isVersion).map((version) => ({
    number: version.number,
    source: version.source,
    author: version.author,
    at: typeof version.at === "number" && Number.isFinite(version.at) ? version.at : 0,
    ...(typeof version.message === "string" && version.message ? { message: version.message } : {}),
    parent: typeof version.parent === "number" ? version.parent : null,
    ...(typeof version.label === "string" && version.label ? { label: version.label } : {}),
    sha256:
      typeof version.sha256 === "string" && /^[0-9a-f]{64}$/.test(version.sha256)
        ? version.sha256
        : sha256Hex(version.source),
  })) : [];
  const unique = [...new Map(parsed.map((version) => [version.number, version])).values()];
  if (unique.length > 0) return unique.sort((a, b) => a.number - b.number);
  return [];
}

function readRawScripts(): StoredScript[] {
  const raw = userData.getJSON<unknown>(SCRIPTS_KEY, []);
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((item) => {
    if (typeof item !== "object" || item === null) return [];
    const record = item as Record<string, unknown>;
    if (typeof record.id !== "string" || typeof record.source !== "string") return [];
    const source = record.source;
    let versions = normalizeVersions(record.versions);
    if (versions.length === 0) {
      versions = [{ number: 1, source, author: "owner", at: 0, parent: null }];
    }
    return [
      {
        id: record.id,
        name: typeof record.name === "string" && record.name ? record.name : "Untitled",
        source,
        versions,
        ...(typeof record.appliedVersion === "number" &&
        Number.isInteger(record.appliedVersion) &&
        record.appliedVersion > 0
          ? { appliedVersion: record.appliedVersion }
          : {}),
      },
    ];
  });
}

function writeRawScripts(scripts: StoredScript[]): void {
  userData.setJSON(SCRIPTS_KEY, scripts);
}

interface LegacyRevision {
  at: number;
  text: string;
}

function isLegacyRevision(value: unknown): value is LegacyRevision {
  if (typeof value !== "object" || value === null) return false;
  const record = value as Record<string, unknown>;
  return typeof record.at === "number" && typeof record.text === "string";
}

const legacyChecks = new Set<string>();

/**
 * A migrated legacy edit becomes live only when the sandbox compiles it.
 * Otherwise the applied pointer stays absent (native/seed keeps drawing) and
 * the imported text stays an unapplied version.
 */
function applyLegacyIfCompiles(id: string, version: number, source: string): void {
  const checkKey = `${id}:${version}`;
  if (legacyChecks.has(checkKey)) return;
  legacyChecks.add(checkKey);
  void runScript(source, [])
    .then((result) => {
      legacyChecks.delete(checkKey);
      if (!result.ok) return;
      const scripts = readRawScripts();
      const index = scripts.findIndex((item) => item.id === id);
      if (index < 0) return;
      const script = scripts[index]!;
      if (script.appliedVersion !== undefined) return;
      const latest = script.versions?.at(-1);
      if (!latest || latest.number !== version || latest.source !== source) return;
      scripts[index] = { ...script, appliedVersion: version };
      writeRawScripts(scripts);
      notify();
    })
    .catch(() => {
      legacyChecks.delete(checkKey);
    });
}

/**
 * Import the old per-type function-expression revisions once, as history
 * versions authored `import`. The legacy key is removed afterward.
 */
export function importLegacyRevisions(): void {
  const raw = userData.get(LEGACY_REVISIONS_KEY);
  if (raw === null) return;
  let parsed: unknown = null;
  try {
    parsed = JSON.parse(raw);
  } catch {
    parsed = null;
  }
  const scripts = readRawScripts();
  const pending: Array<{ id: string; version: number; source: string }> = [];
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    for (const [type, list] of Object.entries(parsed as Record<string, unknown>)) {
      if (!Array.isArray(list)) continue;
      const revisions = list.filter(isLegacyRevision).sort((a, b) => a.at - b.at);
      if (revisions.length === 0) continue;
      const id = builtinScriptId(type);
      const index = scripts.findIndex((item) => item.id === id);
      const existing = index >= 0 ? scripts[index]! : undefined;
      const versions = [...(existing?.versions ?? [])];
      let imported = false;
      for (const revision of revisions) {
        const latest = versions.at(-1);
        if (latest?.source === revision.text) continue;
        versions.push({
          number: (latest?.number ?? 0) + 1,
          source: revision.text,
          author: "import",
          at: revision.at,
          parent: latest?.number ?? null,
          sha256: sha256Hex(revision.text),
        });
        imported = true;
      }
      const latest = versions.at(-1);
      const record: StoredScript = {
        id,
        name: existing?.name ?? type,
        source: latest?.source ?? existing?.source ?? "",
        versions,
        ...(existing?.appliedVersion !== undefined
          ? { appliedVersion: existing.appliedVersion }
          : {}),
      };
      if (index >= 0) scripts[index] = record;
      else scripts.push(record);
      if (
        imported &&
        record.appliedVersion === undefined &&
        latest &&
        record.source === latest.source
      ) {
        pending.push({ id, version: latest.number, source: latest.source });
      }
    }
  }
  writeRawScripts(scripts);
  userData.remove(LEGACY_REVISIONS_KEY);
  for (const item of pending) applyLegacyIfCompiles(item.id, item.version, item.source);
}

export function readScripts(): StoredScript[] {
  importLegacyRevisions();
  return readRawScripts();
}

/** Versions of one script, oldest first. */
export function scriptVersions(id: string): ScriptVersion[] {
  const script = readScripts().find((item) => item.id === id);
  return script?.versions ? [...script.versions].sort((a, b) => a.number - b.number) : [];
}

/**
 * Upsert by id; a changed source appends a numbered version, identical text
 * keeps the latest one. Another device's edits survive because the driver
 * merges on rev.
 */
export function saveScript(script: StoredScript): StoredScript[] {
  const all = readScripts();
  const existing = all.find((item) => item.id === script.id);
  const versions = [...(existing?.versions ?? [])];
  const latest = versions.at(-1);
  if (!latest || latest.source !== script.source) {
    const message = script.message?.trim();
    versions.push({
      number: (latest?.number ?? 0) + 1,
      source: script.source,
      author: "owner",
      at: Date.now(),
      ...(message ? { message } : {}),
      parent: latest?.number ?? null,
      sha256: sha256Hex(script.source),
    });
  }
  const appliedVersion =
    script.appliedVersion !== undefined ? script.appliedVersion : existing?.appliedVersion;
  const next = all.filter((item) => item.id !== script.id);
  next.push({
    id: script.id,
    name: script.name,
    source: script.source,
    versions,
    ...(appliedVersion !== undefined ? { appliedVersion } : {}),
  });
  writeRawScripts(next);
  return next;
}

/** Append a new version from an older one; history is never rewritten. */
export function restoreScriptVersion(
  id: string,
  number: number,
  message?: string,
): ScriptVersion | null {
  const all = readScripts();
  const index = all.findIndex((item) => item.id === id);
  if (index < 0) return null;
  const existing = all[index]!;
  const versions = [...(existing.versions ?? [])];
  const target = versions.find((version) => version.number === number);
  if (!target) return null;
  const latest = versions.at(-1);
  let restored = latest ?? null;
  if (!latest || latest.source !== target.source) {
    restored = {
      number: (latest?.number ?? 0) + 1,
      source: target.source,
      author: "owner",
      at: Date.now(),
      message: message?.trim() || `Restore version ${number}`,
      parent: latest?.number ?? null,
      sha256: sha256Hex(target.source),
    };
    versions.push(restored);
  }
  all[index] = { ...existing, source: target.source, versions };
  writeRawScripts(all);
  return restored;
}

/** Point the applied pointer at an existing version; null clears it. */
export function applyScriptVersion(id: string, number: number | null): StoredScript | null {
  const all = readScripts();
  const index = all.findIndex((item) => item.id === id);
  if (index < 0) return null;
  const existing = all[index]!;
  if (number === null) {
    const updated = { ...existing };
    delete updated.appliedVersion;
    all[index] = updated;
    writeRawScripts(all);
    return updated;
  }
  if (!(existing.versions ?? []).some((version) => version.number === number)) return null;
  const updated = { ...existing, appliedVersion: number };
  all[index] = updated;
  writeRawScripts(all);
  return updated;
}

/** Name or tag one version; an empty label clears the tag. */
export function labelScriptVersion(id: string, number: number, label: string): void {
  const all = readScripts();
  const index = all.findIndex((item) => item.id === id);
  if (index < 0) return;
  const existing = all[index]!;
  const versions = (existing.versions ?? []).map((version) => {
    if (version.number !== number) return version;
    const trimmed = label.trim();
    if (!trimmed) {
      const rest = { ...version };
      delete rest.label;
      return rest;
    }
    return { ...version, label: trimmed };
  });
  all[index] = { ...existing, versions };
  writeRawScripts(all);
}

export function scriptAppliedVersion(id: string): number | null {
  const script = readScripts().find((item) => item.id === id);
  return script?.appliedVersion ?? null;
}

/** Whether a stored script record exists for this id, applied or draft. */
export function scriptExists(id: string): boolean {
  return readScripts().some((item) => item.id === id);
}

/** Source of the version charts and alerts run, if one is applied. */
export function scriptAppliedSource(id: string): string | undefined {
  const script = readScripts().find((item) => item.id === id);
  if (!script?.appliedVersion) return undefined;
  return script.versions?.find((version) => version.number === script.appliedVersion)?.source;
}

export type DiffLineKind = "same" | "added" | "removed";

export interface DiffLine {
  kind: DiffLineKind;
  text: string;
}

/**
 * Line diff for the history view. Common prefix/suffix are trimmed first so
 * editing one line of a big script stays linear; the middle uses an LCS table
 * with a size guard.
 */
// ponytail: LCS over the changed middle; a huge wholly rewritten pair marks the
// whole middle changed instead of allocating a quadratic table.
export function diffScriptLines(before: string, after: string): DiffLine[] {
  const a = before.split("\n");
  const b = after.split("\n");
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) prefix += 1;
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }
  const middleA = a.slice(prefix, a.length - suffix);
  const middleB = b.slice(prefix, b.length - suffix);
  const result: DiffLine[] = [];
  for (let i = 0; i < prefix; i += 1) result.push({ kind: "same", text: a[i]! });

  if (middleA.length * middleB.length > 4_000_000) {
    for (const text of middleA) result.push({ kind: "removed", text });
    for (const text of middleB) result.push({ kind: "added", text });
  } else {
    const rows = middleA.length;
    const cols = middleB.length;
    const table: Uint32Array[] = Array.from({ length: rows + 1 }, () => new Uint32Array(cols + 1));
    for (let i = rows - 1; i >= 0; i -= 1) {
      for (let j = cols - 1; j >= 0; j -= 1) {
        table[i]![j] =
          middleA[i] === middleB[j]
            ? table[i + 1]![j + 1]! + 1
            : Math.max(table[i + 1]![j]!, table[i]![j + 1]!);
      }
    }
    let i = 0;
    let j = 0;
    while (i < rows && j < cols) {
      if (middleA[i] === middleB[j]) {
        result.push({ kind: "same", text: middleA[i]! });
        i += 1;
        j += 1;
      } else if (table[i + 1]![j]! >= table[i]![j + 1]!) {
        result.push({ kind: "removed", text: middleA[i]! });
        i += 1;
      } else {
        result.push({ kind: "added", text: middleB[j]! });
        j += 1;
      }
    }
    while (i < rows) {
      result.push({ kind: "removed", text: middleA[i]! });
      i += 1;
    }
    while (j < cols) {
      result.push({ kind: "added", text: middleB[j]! });
      j += 1;
    }
  }

  for (let k = a.length - suffix; k < a.length; k += 1) {
    result.push({ kind: "same", text: a[k]! });
  }
  return result;
}

export function deleteScript(id: string): StoredScript[] {
  const next = readScripts().filter((item) => item.id !== id);
  writeRawScripts(next);
  return next;
}

/** The script's declared `name`, for the library list; no run needed. */
export function scriptName(source: string, fallback: string): string {
  const match = /name\s*:\s*["'`]([^"'`]+)["'`]/.exec(source);
  return match?.[1] ?? fallback;
}

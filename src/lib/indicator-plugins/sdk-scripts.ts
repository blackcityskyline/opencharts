import type { ScriptHost } from "../../sdk/host/client";
import type { RunOptions } from "../../sdk/host/protocol";
import type { Candle, ScriptError, ScriptResult } from "../../sdk/runtime";
import { userData } from "../user-data.ts";
import type {
  DrawingsSpec,
  IndicatorContext,
  IndicatorOutput,
  IndicatorPlugin,
  LineStyleName,
  MarkerSpec,
  SeriesSpec,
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
function runKey(source: string, candles: Candle[], inputs: Record<string, number>): string {
  const last = candles.at(-1);
  return `${candles.length}:${last?.time ?? 0}:${last?.close ?? 0}:${JSON.stringify(inputs)}:${source}`;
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
  inputs: Record<string, number> = {},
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
): error is { kind: ScriptError["kind"]; message: string; bar?: number; name: string } {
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
    };
  }
  return {
    kind: "host",
    message: error instanceof Error ? error.message : String(error),
  };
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
  inputs: Record<string, number>,
): ScriptResult | undefined {
  const key = runKey(source, candles, inputs);
  const previous = entries.get(uid);
  if (previous?.key === key) return previous.result;

  const cached = runs.get(key);
  if (cached) {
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
export function toDrawings(result: ScriptResult): DrawingsSpec {
  return {
    boxes: (result.boxes ?? []).map((box) => ({
      time1: box.time1,
      time2: box.time2,
      price1: box.price1,
      price2: box.price2,
      color: box.color,
      borderColor: box.borderColor,
      extendRight: box.extendRight,
      text: box.text,
    })),
    lines: (result.lines ?? []).map((line) => ({
      time1: line.time1,
      time2: line.time2,
      price1: line.price1,
      price2: line.price2,
      color: line.color,
      width: line.width,
      lineStyle: lineStyle(line.lineStyle),
      extendRight: line.extendRight,
    })),
    labels: (result.labels ?? []).map((label) => ({
      time: label.time,
      price: label.price,
      text: label.text,
      color: label.color,
    })),
    bg: (result.bg ?? []).map(([time, color]) => ({ time, color })),
  };
}

/** `ScriptResult` → what the renderer draws. */
function toOutput(result: ScriptResult | undefined): IndicatorOutput {
  if (!result?.ok) return { series: [] };

  const series: SeriesSpec[] = Object.entries(result.plots).map(([key, points], index) => {
    const color = points.find((point) => point.color)?.color ?? PALETTE[index % PALETTE.length]!;
    return {
      key,
      kind: "line",
      scale: "right",
      color,
      points: points.map((point) => ({ time: point.time, value: point.value })),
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

  return { series, levels, markers, drawings: toDrawings(result) };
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
  inputs: Record<string, number>,
): IndicatorOutput {
  if (!source.trim()) return { series: [] };
  const bars = toCandles(candles);
  return toOutput(resultFor(uid, source, bars, inputs));
}

export const SDK_SCRIPT_PLUGIN: IndicatorPlugin = {
  id: SDK_SCRIPT_ID,
  label: "Script",
  // Scripts draw on the price pane by default; the editor moves a
  // non-overlay declaration to a panel, and the menu can move it any time.
  pane: "overlay",
  color: PALETTE[0]!,
  // ponytail: inputs stay at the script's declared defaults; a settings panel
  // generated from `declaration.inputs` is the next step, when someone asks.
  params: [],
  // Plot colours come from the script's `plots` declaration; these two cover
  // what it does not declare. Both only bite when the user changes them.
  style: [
    { target: "levels", kind: "color", label: "Level colour", default: PALETTE[0]! },
    { target: "markers", kind: "color", label: "Marker colour", default: PALETTE[0]! },
  ],
  compute(candles, params, ctx: IndicatorContext) {
    return scriptOutput(ctx.uid ?? "", ctx.source ?? "", candles, params);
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
}

export interface StoredScript {
  id: string;
  name: string;
  source: string;
  versions?: ScriptVersion[];
}

/** Stable id for the edited-source script of a built-in indicator. */
export function builtinScriptId(type: string): string {
  return `builtin:${type}`;
}

function isVersion(value: unknown): value is ScriptVersion {
  if (typeof value !== "object" || value === null) return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.number === "number" &&
    Number.isInteger(record.number) &&
    record.number > 0 &&
    typeof record.source === "string" &&
    typeof record.author === "string"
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
  if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
    for (const [type, list] of Object.entries(parsed as Record<string, unknown>)) {
      if (!Array.isArray(list)) continue;
      const revisions = list.filter(isLegacyRevision).sort((a, b) => a.at - b.at);
      if (revisions.length === 0) continue;
      const id = builtinScriptId(type);
      const index = scripts.findIndex((item) => item.id === id);
      const existing = index >= 0 ? scripts[index]! : undefined;
      const versions = [...(existing?.versions ?? [])];
      for (const revision of revisions) {
        const latest = versions.at(-1);
        if (latest?.source === revision.text) continue;
        versions.push({
          number: (latest?.number ?? 0) + 1,
          source: revision.text,
          author: "import",
          at: revision.at,
          parent: latest?.number ?? null,
        });
      }
      const latest = versions.at(-1);
      const record: StoredScript = {
        id,
        name: existing?.name ?? type,
        source: latest?.source ?? existing?.source ?? "",
        versions,
      };
      if (index >= 0) scripts[index] = record;
      else scripts.push(record);
    }
  }
  writeRawScripts(scripts);
  userData.remove(LEGACY_REVISIONS_KEY);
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
    versions.push({
      number: (latest?.number ?? 0) + 1,
      source: script.source,
      author: "owner",
      at: Date.now(),
      parent: latest?.number ?? null,
    });
  }
  const next = all.filter((item) => item.id !== script.id);
  next.push({
    id: script.id,
    name: script.name,
    source: script.source,
    versions,
  });
  writeRawScripts(next);
  return next;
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

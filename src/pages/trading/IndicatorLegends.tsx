import {
  ArrowDown,
  ArrowUp,
  Bell,
  Braces,
  ChevronDown,
  ChevronRight,
  Code2,
  Copy,
  Eye,
  EyeOff,
  ListTree,
  MoreHorizontal,
  MoveVertical,
  Pin,
  Settings,
  Trash2,
  X,
} from "lucide-react";
import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { IChartApi } from "lightweight-charts";
import type { Candle, ScriptError } from "../../sdk/runtime.ts";
import type { ScriptEditorError } from "./ScriptEditor.tsx";
import {
  SDK_SCRIPT_ID,
  applyScriptVersion,
  builtinScriptId,
  diffScriptLines,
  labelScriptVersion,
  readScripts,
  restoreScriptVersion,
  runScript,
  saveScript,
  scriptAllowedObjectIds,
  scriptAllowedStyleKeys,
  scriptAppliedVersion,
  scriptInstanceSource,
  scriptCandles,
  scriptError,
  scriptName,
  scriptVersions,
  exportScriptFile,
  parseScriptFile,
  saveImportedScript,
  subscribeScripts,
  type ScriptVersion,
  type StoredScript,
} from "../../lib/indicator-plugins/sdk-scripts.ts";
import { builtinSeedSource } from "../../lib/indicator-plugins/builtin-sources.ts";
import { rootInstance, type ZOrderMove } from "../../lib/indicator-plugins/instances.ts";
import {
  INDICATOR_REGISTRY,
  findIndicator,
  findIndicatorConfig,
} from "../../lib/indicator-plugins/registry.ts";
import type {
  AlertCondition,
  IndicatorAlert,
  IndicatorInstance,
  IntervalMode,
  PinScale,
} from "../../lib/indicator-plugins/types.ts";
import { uid } from "../../lib/uid.ts";
import { cn } from "../../lib/utils.ts";
import { TIMEFRAMES, type Timeframe } from "./constants.ts";
import { visibleOnInterval } from "./indicator-visibility.ts";
import { CONDITION_LABELS } from "./alerts-view.ts";
import type { PaneLegendAnchor } from "./useIndicators.ts";

const ScriptEditor = lazy(() =>
  import("./ScriptEditor.tsx").then((module) => ({ default: module.ScriptEditor })),
);

/**
 * TradingView-style indicator legends.
 *
 * Every indicator names itself in the top-left of the area it draws in: the
 * price pane's overlays sit under the symbol / bid-ask rows, a separate pane's
 * indicators sit at that pane's top. Hovering a row reveals its glyph buttons;
 * the kebab carries the context menu.
 */

type Patch = Partial<Omit<IndicatorInstance, "uid" | "type">>;

export interface IndicatorLegendsProps {
  anchors: PaneLegendAnchor[];
  instances: IndicatorInstance[];
  timeframe: Timeframe;
  chartRef: React.RefObject<IChartApi | null>;
  /** Open chart candles, for running a script draft against the live chart. */
  candles?: Candle[];
  /** The replay slice, when a replay session is active. */
  replayCandles?: Candle[];
  onUpdate?: (uid: string, patch: Patch) => void;
  onRemove?: (uid: string) => void;
  onAdd?: (type: string, parentUid?: string) => void;
  onDuplicate?: (uid: string) => void;
  onReorder?: (uid: string, move: ZOrderMove) => void;
  /** Open settings in the floating panel over the chart. */
  onOpenSettings?: (uid: string) => void;
}

const PRICE_KEY = "__price";

const INTERVAL_MODES: Array<{ mode: IntervalMode; label: string }> = [
  { mode: "currentAndAbove", label: "Current interval and above" },
  { mode: "currentAndBelow", label: "Current and below" },
  { mode: "currentOnly", label: "Current only" },
  { mode: "all", label: "All intervals" },
];

const PIN_LABELS: Record<PinScale, string> = {
  right: "right scale",
  newRight: "new right scale",
  newLeft: "new left scale",
  none: "no scale",
};

function usePaneTops(
  anchors: PaneLegendAnchor[],
  chartRef: React.RefObject<IChartApi | null>,
  rootRef: React.RefObject<HTMLDivElement | null>,
): Record<string, number> {
  const [tops, setTops] = useState<Record<string, number>>({});

  useLayoutEffect(() => {
    const chart = chartRef.current;
    const root = rootRef.current;
    if (!chart || !root) return;

    const measure = () => {
      const rect = root.getBoundingClientRect();
      const header = root.parentElement?.querySelector<HTMLElement>("[data-chart-legend-header]");
      const next: Record<string, number> = {
        [PRICE_KEY]: header ? header.getBoundingClientRect().bottom - rect.top + 4 : 42,
      };
      const panes = chart.panes();
      const paneTops: number[] = [];
      let cumulative = 0;
      for (let i = 0; i < panes.length; i++) {
        paneTops[i] = cumulative;
        cumulative += panes[i]?.getHeight() ?? 0;
      }
      for (const anchor of anchors) {
        if (anchor.placement !== "overlay") {
          next[anchor.key] = (paneTops[anchor.pane.paneIndex()] ?? 0) + 4;
        }
      }
      setTops(next);
    };

    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    for (const anchor of anchors) {
      const element = anchor.pane.getHTMLElement();
      if (element) observer.observe(element);
    }
    window.addEventListener("resize", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [anchors, chartRef, rootRef]);

  return tops;
}

function MenuItem({
  icon,
  label,
  hint,
  onClick,
  checked,
  disabled,
}: {
  icon?: ReactNode;
  label: string;
  hint?: string;
  onClick?: () => void;
  checked?: boolean;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      title={hint}
      onClick={onClick}
      className={cn(
        "flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] hover:bg-secondary",
        disabled ? "cursor-default text-muted-foreground/50" : "text-foreground",
      )}
    >
      <span className="flex icon-sm items-center justify-center opacity-70">
        {icon ?? (checked ? "✓" : null)}
      </span>
      <span className="flex-1 truncate">{label}</span>
    </button>
  );
}

function SubMenu({ label, icon, children }: { label: string; icon?: ReactNode; children: ReactNode }) {
  return (
    <div className="group/sub relative">
      <button
        type="button"
        className="flex w-full items-center gap-2 px-2 py-1 text-left text-[11px] text-foreground hover:bg-secondary"
      >
        <span className="flex icon-sm items-center justify-center opacity-70">{icon}</span>
        <span className="flex-1 truncate">{label}</span>
        <ChevronRight className="icon-xs opacity-60" />
      </button>
      <div className="invisible absolute left-full top-0 z-50 min-w-48 rounded-control border border-outline bg-card py-1 shadow-xl group-focus-within/sub:visible group-hover/sub:visible">
        {children}
      </div>
    </div>
  );
}

export function SourceDialog({
  instance,
  candles,
  replayCandles,
  onUpdate,
  onClose,
}: {
  instance: IndicatorInstance;
  candles?: Candle[];
  replayCandles?: Candle[];
  onUpdate: (patch: Patch) => void;
  onClose: () => void;
}) {
  const plugin = findIndicator(instance.type);
  const isScript = instance.type === SDK_SCRIPT_ID;
  const [scriptId] = useState(
    isScript ? instance.uid : plugin ? builtinScriptId(plugin.id) : instance.uid,
  );
  const [text, setText] = useState(() => {
    const stored = readScripts().find((item) => item.id === scriptId)?.source;
    if (stored !== undefined) return stored;
    if (instance.source !== undefined) return instance.source;
    if (isScript) return "";
    return plugin ? builtinSeedSource(plugin) : "";
  });
  const textRef = useRef(text);
  useEffect(() => {
    textRef.current = text;
  }, [text]);
  const [message, setMessage] = useState("");
  const [error, setError] = useState<ScriptEditorError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [runOutput, setRunOutput] = useState<string[] | null>(null);
  const [saved, setSaved] = useState(false);
  const [importPreview, setImportPreview] = useState<StoredScript | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [versions, setVersions] = useState<ScriptVersion[]>(() => scriptVersions(scriptId));
  const [appliedVersion, setAppliedVersion] = useState<number | null>(() =>
    scriptAppliedVersion(scriptId),
  );
  const [diffBase, setDiffBase] = useState<number | null>(null);
  const [diffCompare, setDiffCompare] = useState<number | null>(null);
  if (!plugin) return null;

  /** The declaration's `overlay` flag decides the pane, read without running it. */
  const declaredPane = (source: string): "below" | undefined | null => {
    const match = /\boverlay\s*:\s*(true|false)\b/.exec(source);
    if (!match) return null;
    return match[1] === "false" ? "below" : undefined;
  };

  const refresh = () => {
    setVersions(scriptVersions(scriptId));
    setAppliedVersion(scriptAppliedVersion(scriptId));
  };

  const save = () => {
    const before = scriptVersions(scriptId).at(-1)?.number ?? 0;
    const current = textRef.current;
    saveScript({
      id: scriptId,
      name: scriptName(current, plugin.label),
      source: current,
      message: message.trim() || undefined,
    });
    const next = scriptVersions(scriptId);
    const latest = next.at(-1);
    setVersions(next);
    setAppliedVersion(scriptAppliedVersion(scriptId));
    setMessage("");
    setError(null);
    setSaved(true);
    setNotice(
      latest && latest.number > before
        ? `Saved version #${latest.number} as a draft. Apply it to run it on the chart.`
        : "No changes to save.",
    );
  };

  const apply = () => {
    const current = textRef.current;
    let latest = scriptVersions(scriptId).at(-1);
    if (!latest || latest.source !== current) {
      saveScript({
        id: scriptId,
        name: scriptName(current, plugin.label),
        source: current,
        message: message.trim() || undefined,
      });
      setMessage("");
      latest = scriptVersions(scriptId).at(-1);
    }
    if (!latest) return;
    applyScriptVersion(scriptId, latest.number);
    refresh();
    const pane = declaredPane(latest.source);
    onUpdate(pane === null ? { source: latest.source } : { source: latest.source, pane });
    setError(null);
    setSaved(false);
    setNotice(`Applied version #${latest.number}.`);
  };

  const execute = (sourceBars: Candle[], replay: boolean) => {
    setSaved(false);
    setError(null);
    setRunOutput(null);
    setNotice("Running…");
    void runScript(textRef.current, sourceBars, instance.params).then((result) => {
      const failure: ScriptEditorError | null = result.ok
        ? null
        : ((result.error ?? { kind: "runtime", message: "failed" }) as ScriptError);
      setError(failure);
      setRunOutput(result.logs ?? []);
      const bars = sourceBars.length;
      setNotice(
        failure
          ? null
          : replay
            ? `Ran replay on ${bars} bars, ${Object.keys(result.plots).length} plot(s).`
            : `Ran on ${bars} bars, ${Object.keys(result.plots).length} plot(s).`,
      );
    });
  };

  const exportCurrent = () => {
    const stored = readScripts().find((item) => item.id === scriptId);
    const script: StoredScript = stored ?? {
      id: scriptId,
      name: scriptName(textRef.current, plugin.label),
      source: textRef.current,
      versions: [
        {
          number: 1,
          source: textRef.current,
          author: "owner",
          at: Date.now(),
          parent: null,
        },
      ],
    };
    const content = exportScriptFile(script);
    const blob = new Blob([content], { type: "application/json" });
    const link = document.createElement("a");
    const url =
      typeof URL.createObjectURL === "function"
        ? URL.createObjectURL(blob)
        : `data:application/json;charset=utf-8,${encodeURIComponent(content)}`;
    link.href = url;
    link.download = `${script.name.replace(/[^A-Za-z0-9._-]+/g, "-") || "script"}.opencharts-script.json`;
    link.click();
    if (url.startsWith("blob:")) URL.revokeObjectURL(url);
  };

  const readImportFile = async (file: File): Promise<void> => {
    let raw: string;
    try {
      raw = typeof file.text === "function"
        ? await file.text()
        : await new Promise<string>((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => resolve(String(reader.result ?? ""));
            reader.onerror = () => reject(reader.error);
            reader.readAsText(file);
          });
    } catch {
      setImportError("could not read the selected script file");
      setImportPreview(null);
      return;
    }
    const parsed = parseScriptFile(raw);
    if (!parsed.ok) {
      setImportError(parsed.error);
      setImportPreview(null);
      return;
    }
    setImportError(null);
    setImportPreview(parsed.script);
  };

  const confirmImport = () => {
    if (!importPreview) return;
    // The dialog edits one placed instance's script record. Keep that binding when
    // the file came from another install (or script), so Save/Apply touch the
    // record the chart reads; the file id is not a second live instance.
    const savedScripts = saveImportedScript({ ...importPreview, id: scriptId });
    const imported = savedScripts.find((item) => item.id === scriptId) ?? importPreview;
    textRef.current = imported.source;
    setText(imported.source);
    setVersions(scriptVersions(scriptId));
    setAppliedVersion(null);
    setImportPreview(null);
    setImportError(null);
    setError(null);
    setSaved(false);
    setNotice("Imported as a draft authored import. Apply it to run it on the chart.");
  };

  const run = () => execute(candles ?? scriptCandles(instance.uid), false);
  const runReplay = () => execute(replayCandles ?? [], true);

  const versionTime = (version: ScriptVersion): string =>
    version.at > 0 ? new Date(version.at).toLocaleString() : "unknown time";

  const restore = (version: ScriptVersion) => {
    const before = scriptVersions(scriptId).at(-1)?.number ?? 0;
    const restored = restoreScriptVersion(scriptId, version.number);
    textRef.current = version.source;
    setText(version.source);
    setError(null);
    setRunOutput(null);
    setSaved(false);
    refresh();
    setNotice(
      restored && restored.number > before
        ? `Restored version #${version.number} as version #${restored.number}. Apply it to run it.`
        : `Version #${version.number} is already the latest draft.`,
    );
  };

  const tag = (number: number, label: string) => {
    labelScriptVersion(scriptId, number, label);
    setVersions(scriptVersions(scriptId));
  };

  const reset = () => {
    const seed = isScript ? "" : builtinSeedSource(plugin);
    textRef.current = seed;
    setText(seed);
    onUpdate({ source: undefined, pane: undefined });
    saveScript({ id: scriptId, name: scriptName(seed, plugin.label), source: seed });
    applyScriptVersion(scriptId, null);
    refresh();
    setError(null);
    setRunOutput(null);
    setNotice(isScript ? "Cleared the script." : "Restored the built-in source.");
    setSaved(false);
  };

  const baseNumber =
    diffBase !== null && versions.some((version) => version.number === diffBase)
      ? diffBase
      : versions[0]?.number;
  const compareNumber =
    diffCompare !== null && versions.some((version) => version.number === diffCompare)
      ? diffCompare
      : versions.at(-1)?.number;
  const baseVersion = versions.find((version) => version.number === baseNumber);
  const compareVersion = versions.find((version) => version.number === compareNumber);
  const diff =
    baseVersion && compareVersion ? diffScriptLines(baseVersion.source, compareVersion.source) : [];

  return (
    <Modal title={`${plugin.label} source`} onClose={onClose} full>
      <div className="flex min-h-0 flex-1 flex-col gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={run}
            className="rounded-control border border-outline px-2 py-1 text-[11px]"
          >
            Run
          </button>
          {replayCandles !== undefined && (
            <button
              type="button"
              onClick={runReplay}
              className="rounded-control border border-outline px-2 py-1 text-[11px]"
            >
              Run replay
            </button>
          )}
          <button
            type="button"
            onClick={save}
            className="rounded-control border border-outline px-2 py-1 text-[11px]"
          >
            Save
          </button>
          <button
            type="button"
            onClick={apply}
            className="rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground"
          >
            Apply
          </button>
          <button
            type="button"
            onClick={reset}
            className="rounded-control border border-outline px-2 py-1 text-[11px]"
          >
            Reset
          </button>
          <button
            type="button"
            onClick={() => navigator.clipboard.writeText(textRef.current)}
            className="rounded-control border border-outline px-2 py-1 text-[11px]"
          >
            Copy
          </button>
          <button
            type="button"
            data-export-script
            onClick={exportCurrent}
            className="rounded-control border border-outline px-2 py-1 text-[11px]"
          >
            Export
          </button>
          <label className="cursor-pointer rounded-control border border-outline px-2 py-1 text-[11px]">
            Import
            <input
              type="file"
              aria-label="Import script file"
              accept=".json,.opencharts-script,application/json"
              className="hidden"
              onChange={(event) => {
                const input = event.currentTarget;
                const file = input.files?.[0];
                if (!file) return;
                void readImportFile(file).finally(() => {
                  input.value = "";
                });
              }}
            />
          </label>
          <input
            aria-label="Version message"
            value={message}
            onChange={(event) => setMessage(event.target.value)}
            placeholder="Version message"
            className="w-40 rounded-control border border-outline bg-secondary px-1.5 py-1 text-[11px] text-foreground"
          />
          <span className="text-[11px] text-muted-foreground">
            {saved ? "Saved." : "Tab inserts spaces, Ctrl/Cmd+S saves, Esc closes."}
          </span>
        </div>

        {importError && (
          <p
            data-script-import-error
            className="rounded-control border border-outline bg-red-500/10 px-2 py-1 text-[11px] text-red-300"
          >
            {importError}
          </p>
        )}
        {importPreview && (
          <section
            data-script-import-preview
            className="shrink-0 rounded-control border border-outline bg-background p-2"
          >
            <div className="flex items-center gap-2">
              <span className="text-[11px] font-medium text-foreground">
                Import {importPreview.name} ({importPreview.versions?.length ?? 0} versions)
              </span>
              <button
                type="button"
                onClick={confirmImport}
                className="rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground"
              >
                Save imported draft
              </button>
              <button
                type="button"
                onClick={() => {
                  setImportPreview(null);
                  setImportError(null);
                }}
                className="rounded-control border border-outline px-2 py-1 text-[11px]"
              >
                Cancel
              </button>
            </div>
            <pre
              data-import-source
              className="mt-1 max-h-32 overflow-auto whitespace-pre-wrap font-mono text-[10px] text-muted-foreground"
            >
              {importPreview.source}
            </pre>
          </section>
        )}

        <div className="flex min-h-0 flex-1 gap-2">
          <div className="flex min-h-0 flex-1 flex-col gap-1">
            <div
              data-source-editor
              className="flex min-h-0 flex-1 overflow-hidden rounded-control border border-outline bg-background"
            >
              <Suspense
                fallback={
                  <div className="p-2 text-[11px] text-muted-foreground">Loading editor…</div>
                }
              >
                <ScriptEditor
                  value={text}
                  onChange={(next) => {
                    textRef.current = next;
                    setText(next);
                    setSaved(false);
                    setNotice(null);
                    setError(null);
                  }}
                  onSave={save}
                  error={error}
                />
              </Suspense>
            </div>
            <p className="text-[11px] text-muted-foreground">
              SDK script{" "}
              <code>{"indicator({ ... })"}</code>. Runs only in the sandbox;{" "}
              <code>c.ta</code>, <code>c.plot</code>, <code>c.mark</code> and{" "}
              <code>input.*</code> are in scope.
            </p>
            {error && error.line === undefined && (
              <p
                data-source-error
                className="whitespace-pre-wrap rounded-control border border-outline bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-300"
              >
                {`${error.message}${error.bar === undefined ? "" : ` (bar ${error.bar})`}`}
              </p>
            )}
            {notice && (
              <p data-source-notice className="text-[11px] text-muted-foreground">
                {notice}
              </p>
            )}
            {runOutput !== null && (
              <section
                data-source-output
                aria-label="Script output"
                className="max-h-28 shrink-0 overflow-auto rounded-control border border-outline bg-background px-2 py-1 font-mono text-[11px] text-muted-foreground"
              >
                {runOutput.length === 0 ? (
                  <p>No console output.</p>
                ) : (
                  runOutput.map((line, index) => <div key={index}>{line}</div>)
                )}
              </section>
            )}
          </div>

          <aside className="flex w-60 shrink-0 flex-col overflow-hidden rounded-control border border-outline">
            <div className="border-b border-outline px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Versions
            </div>
            <div className="min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1">
              {versions.length === 0 && (
                <p className="px-1 py-2 text-[11px] text-muted-foreground">
                  Every save keeps a version.
                </p>
              )}
              {[...versions].reverse().map((version) => (
                <div
                  key={version.number}
                  data-script-version={version.number}
                  className="rounded-control px-1.5 py-1 text-[11px] text-muted-foreground hover:bg-secondary"
                >
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      data-restore-version={version.number}
                      title={`Restore version ${version.number}`}
                      onClick={() => restore(version)}
                      className="min-w-0 flex-1 truncate text-left hover:text-foreground"
                    >
                      #{version.number} · {version.author} · {versionTime(version)}
                    </button>
                    {appliedVersion === version.number && (
                      <span
                        data-applied-version={version.number}
                        className="rounded-control bg-emerald-500/15 px-1 text-[9px] font-medium uppercase text-emerald-400"
                      >
                        applied
                      </span>
                    )}
                  </div>
                  {version.label && (
                    <div data-version-label className="truncate text-[10px] text-primary">
                      {version.label}
                    </div>
                  )}
                  {version.message && (
                    <div data-script-message className="truncate text-[10px] text-foreground/70">
                      {version.message}
                    </div>
                  )}
                  <input
                    aria-label={`Tag version ${version.number}`}
                    value={version.label ?? ""}
                    onChange={(event) => tag(version.number, event.target.value)}
                    placeholder="tag"
                    className="mt-0.5 w-full rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground"
                  />
                </div>
              ))}
            </div>
          </aside>
        </div>

        {versions.length > 0 && (
          <section
            data-script-diff
            className="flex max-h-48 min-h-0 shrink-0 flex-col overflow-hidden rounded-control border border-outline"
          >
            <div className="flex items-center gap-2 border-b border-outline px-2 py-1 text-[10px] text-muted-foreground">
              <span className="font-semibold uppercase tracking-wider">Diff</span>
              <select
                aria-label="Diff base version"
                value={baseNumber ?? ""}
                onChange={(event) => setDiffBase(Number(event.target.value))}
                className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-[10px] text-foreground"
              >
                {versions.map((version) => (
                  <option key={version.number} value={version.number}>
                    #{version.number}
                  </option>
                ))}
              </select>
              <span>vs</span>
              <select
                aria-label="Diff against version"
                value={compareNumber ?? ""}
                onChange={(event) => setDiffCompare(Number(event.target.value))}
                className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-[10px] text-foreground"
              >
                {versions.map((version) => (
                  <option key={version.number} value={version.number}>
                    #{version.number}
                  </option>
                ))}
              </select>
            </div>
            <div className="min-h-0 flex-1 overflow-auto py-1 font-mono text-[11px] leading-5">
              {diff.map((line, index) => (
                <div
                  key={index}
                  data-diff-line={line.kind}
                  data-diff-added={line.kind === "added" ? "" : undefined}
                  data-diff-removed={line.kind === "removed" ? "" : undefined}
                  className={
                    line.kind === "added"
                      ? "bg-emerald-500/10 px-2 text-emerald-300"
                      : line.kind === "removed"
                        ? "bg-red-500/10 px-2 text-red-300"
                        : "px-2 text-muted-foreground"
                  }
                >
                  {line.kind === "added" ? "+ " : line.kind === "removed" ? "- " : "  "}
                  {line.text}
                </div>
              ))}
            </div>
          </section>
        )}
      </div>
    </Modal>
  );
}

/** `datetime-local` wants local `YYYY-MM-DDTHH:mm`; an epoch is UTC. */
function localInput(ms: number | null | undefined): string {
  if (ms == null) return "";
  const date = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`;
}

/**
 * The one alert dialog: adds a new alert, or edits `alert` in place when one
 * is passed (the alerts panel opens it that way).
 */
export function AlertDialog({
  instance,
  timeframe,
  onUpdate,
  onClose,
  alert: editing,
}: {
  instance: IndicatorInstance;
  timeframe: Timeframe;
  onUpdate: (patch: Patch) => void;
  onClose: () => void;
  alert?: IndicatorAlert;
}) {
  const plugin = findIndicator(instance.type);
  const [condition, setCondition] = useState<AlertCondition>(editing?.condition ?? "crossingUp");
  const [value, setValue] = useState(editing?.value ?? 0);
  const [interval, setInterval_] = useState<string>(editing?.interval ?? timeframe);
  const [expiration, setExpiration] = useState(localInput(editing?.expiration));
  const [message, setMessage] = useState(editing?.message ?? "");
  if (!plugin) return null;

  const save = () => {
    const alert: IndicatorAlert = {
      id: editing?.id ?? uid(),
      condition,
      value,
      interval,
      expiration: expiration ? new Date(expiration).getTime() : null,
      message,
      createdAt: editing?.createdAt ?? Date.now(),
    };
    const others = (instance.alerts ?? []).filter((entry) => entry.id !== alert.id);
    onUpdate({ alerts: [...others, alert] });
    onClose();
  };

  return (
    <Modal title={`Add alert — ${plugin.label}`} onClose={onClose}>
      <div className="space-y-2 text-[11px] text-muted-foreground">
        <label className="flex items-center justify-between gap-2">
          Condition
          <select
            value={condition}
            onChange={(e) => setCondition(e.target.value as AlertCondition)}
            className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"
          >
            {(Object.keys(CONDITION_LABELS) as AlertCondition[]).map((c) => (
              <option key={c} value={c}>
                {CONDITION_LABELS[c]}
              </option>
            ))}
          </select>
        </label>
        <label className="flex items-center justify-between gap-2">
          Value
          <input
            type="number"
            value={value}
            onChange={(e) => setValue(Number(e.target.value))}
            className="w-24 rounded-control border border-outline bg-secondary px-1 py-0.5 text-right text-foreground"
          />
        </label>
        <label className="flex items-center justify-between gap-2">
          Interval
          <select
            value={interval}
            onChange={(e) => setInterval_(e.target.value)}
            className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"
          >
            {TIMEFRAMES.map((tf) => (
              <option key={tf} value={tf}>
                {tf}
              </option>
            ))}
          </select>
        </label>
        <label className="flex items-center justify-between gap-2">
          Expiration
          <input
            type="datetime-local"
            value={expiration}
            onChange={(e) => setExpiration(e.target.value)}
            className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"
          />
        </label>
        <label className="flex items-center justify-between gap-2">
          Message
          <input
            value={message}
            onChange={(e) => setMessage(e.target.value)}
            placeholder="optional"
            className="w-40 rounded-control border border-outline bg-secondary px-1 py-0.5 text-foreground"
          />
        </label>
        <p className="text-[10px] text-muted-foreground/70">
          Open-ended when expiration is empty. Alerts evaluate on closed bars.
        </p>
      </div>
      <div className="mt-3 flex justify-end gap-2">
        <button type="button" onClick={onClose} className="rounded-control border border-outline px-2 py-1 text-[11px]">
          Cancel
        </button>
        <button
          type="button"
          onClick={save}
          className="rounded-control bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground"
        >
          {editing ? "Save" : "Create"}
        </button>
      </div>
    </Modal>
  );
}

function TreeDialog({
  instances,
  onUpdate,
  onRemove,
  onClose,
}: {
  instances: IndicatorInstance[];
  onUpdate: (uid: string, patch: Patch) => void;
  onRemove: (uid: string) => void;
  onClose: () => void;
}) {
  return (
    <Modal title="Indicator object tree" onClose={onClose}>
      <div className="space-y-0.5">
        {instances.map((instance) => {
          const config = findIndicatorConfig(instance.type);
          if (!config) return null;
          return (
            <div
              key={instance.uid}
              className="flex items-center gap-2 rounded-control px-1 py-1 text-[11px] hover:bg-secondary"
              style={{ paddingLeft: instance.parentUid ? 20 : 4 }}
            >
              <span className="h-2 w-2 rounded-pill" style={{ backgroundColor: config.color }} />
              <span className="flex-1 truncate">{config.label}</span>
              <button
                type="button"
                title="Visibility"
                onClick={() => onUpdate(instance.uid, { visible: instance.visible === false ? undefined : false })}
                className="text-muted-foreground hover:text-foreground"
              >
                {instance.visible === false ? <EyeOff className="icon-xs" /> : <Eye className="icon-xs" />}
              </button>
              <button
                type="button"
                title="Remove"
                onClick={() => onRemove(instance.uid)}
                className="text-muted-foreground hover:text-foreground"
              >
                <Trash2 className="icon-xs" />
              </button>
            </div>
          );
        })}
        {instances.length === 0 && <p className="text-[11px] text-muted-foreground">No indicators.</p>}
      </div>
    </Modal>
  );
}

/** The legend chip of a script whose last run failed (docs/ROADMAP.md 30.9). */
function ScriptChip({ uid }: { uid: string }) {
  const error = scriptError(uid);
  if (!error) return null;
  const message = `${error.kind}: ${error.message}${error.bar === undefined ? "" : ` (bar ${error.bar})`}`;
  return (
    <span
      data-script-error={uid}
      title={message}
      className="rounded-control bg-red-500/15 px-1 text-[9px] font-medium uppercase text-red-400"
    >
      {error.kind}
    </span>
  );
}

function Modal({
  title,
  onClose,
  children,
  full,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
  full?: boolean;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="pointer-events-auto fixed inset-0 z-[80] flex items-center justify-center bg-black/50 p-6">
      <div
        className={cn(
          "rounded-panel border border-outline bg-card p-3 shadow-2xl",
          full
            ? "flex h-[85vh] w-[min(1100px,92vw)] flex-col overflow-hidden"
            : "max-h-[85vh] w-[340px] overflow-y-auto",
        )}
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <h3 className="text-xs font-semibold text-foreground">{title}</h3>
          <button type="button" onClick={onClose} className="text-muted-foreground hover:text-foreground">
            <X className="icon-md" />
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}

export function IndicatorLegends({
  anchors,
  instances,
  timeframe,
  chartRef,
  candles,
  replayCandles,
  onUpdate,
  onRemove,
  onAdd,
  onDuplicate,
  onReorder,
  onOpenSettings,
}: IndicatorLegendsProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const tops = usePaneTops(anchors, chartRef, rootRef);
  // Script runs finish asynchronously; the chip and override pruning use it.
  const [scriptsTick, setScriptsTick] = useState(0);
  useEffect(() => subscribeScripts(() => setScriptsTick((n) => n + 1)), []);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [menuUid, setMenuUid] = useState<string | null>(null);
  const [sourceUid, setSourceUid] = useState<string | null>(null);
  const [alertUid, setAlertUid] = useState<string | null>(null);
  const [treeOpen, setTreeOpen] = useState(false);

  const groups = useMemo(() => {
    const map = new Map<string, IndicatorInstance[]>();
    for (const instance of instances) {
      const root = rootInstance(instances, instance);
      if (instance.visible === false) continue;
      if (root.visible === false) continue;
      if (!visibleOnInterval(root, timeframe)) continue;
      const config = findIndicatorConfig(instance.type);
      if (!config) continue;
      const rootConfig = findIndicatorConfig(root.type);
      const key = rootConfig?.pane === "overlay" && !root.pane ? PRICE_KEY : root.uid;
      const rows = map.get(key) ?? [];
      rows.push(instance);
      map.set(key, rows);
    }
    return map;
  }, [instances, timeframe]);

  const patch = (uidValue: string, value: Patch) => onUpdate?.(uidValue, value);
  const source = instances.find((i) => i.uid === sourceUid);
  const alert = instances.find((i) => i.uid === alertUid);

  // A rerun can drop a plot or a drawing; its hand override must not linger.
  useEffect(() => {
    if (!onUpdate) return;
    for (const instance of instances) {
      if (!scriptInstanceSource(instance)) continue;
      const nextPatch: Patch = {};
      const allowedStyle = scriptAllowedStyleKeys(instance.uid);
      if (allowedStyle && instance.style) {
        const nextStyle = Object.fromEntries(
          Object.entries(instance.style).filter(([key]) => allowedStyle.has(key)),
        );
        if (Object.keys(nextStyle).length !== Object.keys(instance.style).length) {
          nextPatch.style = nextStyle;
        }
      }
      const allowedObjects = scriptAllowedObjectIds(instance.uid);
      if (allowedObjects && instance.objects) {
        const nextObjects = Object.fromEntries(
          Object.entries(instance.objects).filter(([id]) => allowedObjects.has(id)),
        );
        if (Object.keys(nextObjects).length !== Object.keys(instance.objects).length) {
          nextPatch.objects = nextObjects;
        }
      }
      if (nextPatch.style !== undefined || nextPatch.objects !== undefined) {
        onUpdate(instance.uid, nextPatch);
      }
    }
  }, [instances, scriptsTick, onUpdate]);

  const renderMenu = (instance: IndicatorInstance) => {
    const intervals = instance.intervals;
    const pin = instance.pinScale ?? "right";
    return (
      <>
        <div className="pointer-events-auto fixed inset-0 z-40" onClick={() => setMenuUid(null)} />
        <div className="pointer-events-auto absolute right-0 top-full z-50 w-52 rounded-control border border-outline bg-card py-1 shadow-xl">
          <MenuItem
            icon={<Bell className="icon-xs" />}
            label="Add alert…"
            onClick={() => {
              setAlertUid(instance.uid);
              setMenuUid(null);
            }}
          />
          {onAdd && (
            <SubMenu icon={<ListTree className="icon-xs" />} label="Add indicator on indicator">
              {INDICATOR_REGISTRY.map((config) => (
                <MenuItem
                  key={config.type}
                  label={config.label}
                  onClick={() => {
                    onAdd(config.type, instance.uid);
                    setMenuUid(null);
                  }}
                />
              ))}
            </SubMenu>
          )}
          <SubMenu icon={<MoveVertical className="icon-xs" />} label="Visual order">
            <MenuItem
              label="Bring to front"
              onClick={() => {
                onReorder?.(instance.uid, "front");
                setMenuUid(null);
              }}
            />
            <MenuItem
              label="Send to back"
              onClick={() => {
                onReorder?.(instance.uid, "back");
                setMenuUid(null);
              }}
            />
            <MenuItem
              label="Bring forward"
              onClick={() => {
                onReorder?.(instance.uid, "forward");
                setMenuUid(null);
              }}
            />
            <MenuItem
              label="Send backward"
              onClick={() => {
                onReorder?.(instance.uid, "backward");
                setMenuUid(null);
              }}
            />
          </SubMenu>
          <SubMenu icon={<Eye className="icon-xs" />} label="Visibility on intervals">
            {INTERVAL_MODES.map((entry) => (
              <MenuItem
                key={entry.mode}
                label={entry.label}
                checked={(intervals?.mode ?? "all") === entry.mode}
                onClick={() => {
                  patch(instance.uid, { intervals: { mode: entry.mode, base: timeframe } });
                  setMenuUid(null);
                }}
              />
            ))}
          </SubMenu>
          <SubMenu icon={<ArrowUp className="icon-xs" />} label="Move to">
            <MenuItem
              label="Panel above"
              checked={instance.pane === "above"}
              onClick={() => {
                patch(instance.uid, { pane: "above" });
                setMenuUid(null);
              }}
            />
            <MenuItem
              label="Panel below"
              checked={instance.pane === "below"}
              onClick={() => {
                patch(instance.uid, { pane: "below" });
                setMenuUid(null);
              }}
            />
          </SubMenu>
          <SubMenu icon={<Pin className="icon-xs" />} label={`Pin to scale (now ${PIN_LABELS[pin]})`}>
            {(["right", "newRight", "newLeft", "none"] as PinScale[]).map((scale) => (
              <MenuItem
                key={scale}
                label={PIN_LABELS[scale]}
                checked={pin === scale}
                onClick={() => {
                  patch(instance.uid, { pinScale: scale });
                  setMenuUid(null);
                }}
              />
            ))}
          </SubMenu>
          <MenuItem
            icon={<ArrowDown className="icon-xs" />}
            label="Move tables to bottom panel"
            hint="This indicator has no data table (yet)"
            disabled
          />
          <div className="my-1 border-t border-outline" />
          <MenuItem
            icon={<Code2 className="icon-xs" />}
            label="Source code…"
            onClick={() => {
              setSourceUid(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Copy className="icon-xs" />}
            label="Copy"
            onClick={() => {
              onDuplicate?.(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<EyeOff className="icon-xs" />}
            label="Hide"
            onClick={() => {
              patch(instance.uid, { visible: false });
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Trash2 className="icon-xs" />}
            label="Remove"
            onClick={() => {
              onRemove?.(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<ListTree className="icon-xs" />}
            label="Object tree"
            onClick={() => {
              setTreeOpen(true);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Settings className="icon-xs" />}
            label="Settings"
            onClick={() => {
              onOpenSettings?.(instance.uid);
              setMenuUid(null);
            }}
          />
        </div>
      </>
    );
  };

  return (
    <div ref={rootRef} className="pointer-events-none absolute inset-0 z-10" data-indicator-legends>
      {anchors.map((anchor) => {
        const rows = groups.get(anchor.key);
        if (!rows || rows.length === 0) return null;
        const isCollapsed = collapsed[anchor.key] ?? false;
        return (
          <div
            key={anchor.key}
            className="absolute left-3 w-72"
            style={{ top: tops[anchor.key] ?? 0 }}
          >
            <div className="flex items-start gap-1">
              <button
                type="button"
                title={isCollapsed ? "Expand indicators" : "Collapse indicators"}
                onClick={() =>
                  setCollapsed((prev) => ({ ...prev, [anchor.key]: !isCollapsed }))
                }
                className="pointer-events-auto mt-0.5 rounded-control p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
              >
                {isCollapsed ? (
                  <ChevronRight className="icon-xs" />
                ) : (
                  <ChevronDown className="icon-xs" />
                )}
              </button>
              {!isCollapsed && (
                <div className="min-w-0 space-y-0.5">
                  {rows.map((instance) => {
                    const config = findIndicatorConfig(instance.type);
                    if (!config) return null;
                    const open = menuUid === instance.uid;
                    return (
                      <div
                        key={instance.uid}
                        data-indicator-row
                        // One hover box: the name and every glyph live inside
                        // the same padded, hoverable plate.
                        className="group/row pointer-events-auto relative -ml-1 flex h-5 items-center gap-1 whitespace-nowrap rounded-control px-1.5 text-[11px] hover:bg-secondary/50"
                      >
                        <span
                          className="h-1.5 w-1.5 shrink-0 rounded-pill"
                          style={{ backgroundColor: config.color }}
                        />
                        <button
                          type="button"
                          onClick={() => onOpenSettings?.(instance.uid)}
                          className={cn(
                            "max-w-[170px] truncate hover:underline",
                            instance.visible === false ? "text-muted-foreground line-through" : "text-foreground/90",
                          )}
                        >
                          {config.label}
                        </button>
                        {(instance.type === SDK_SCRIPT_ID || instance.source) && <ScriptChip uid={instance.uid} />}
                        <span className="hidden items-center gap-0.5 group-hover/row:flex group-focus-within/row:flex">
                          <Glyph
                            title={instance.visible === false ? "Show" : "Hide"}
                            onClick={() =>
                              patch(instance.uid, {
                                visible: instance.visible === false ? undefined : false,
                              })
                            }
                          >
                            {instance.visible === false ? (
                              <EyeOff className="icon-xs" />
                            ) : (
                              <Eye className="icon-xs" />
                            )}
                          </Glyph>
                          <Glyph title="Settings" onClick={() => onOpenSettings?.(instance.uid)}>
                            <Settings className="icon-xs" />
                          </Glyph>
                          <Glyph title="Source code" onClick={() => setSourceUid(instance.uid)}>
                            <Braces className="icon-xs" />
                          </Glyph>
                          <Glyph title="Remove" onClick={() => onRemove?.(instance.uid)}>
                            <Trash2 className="icon-xs" />
                          </Glyph>
                          <Glyph
                            title="More"
                            onClick={() => setMenuUid(open ? null : instance.uid)}
                          >
                            <MoreHorizontal className="icon-xs" />
                          </Glyph>
                        </span>
                        {open && renderMenu(instance)}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        );
      })}

      {source && (
        <SourceDialog
          key={source.uid}
          instance={source}
          candles={candles}
          replayCandles={replayCandles}
          onUpdate={(value) => onUpdate?.(source.uid, value)}
          onClose={() => setSourceUid(null)}
        />
      )}
      {alert && (
        <AlertDialog
          key={alert.uid}
          instance={alert}
          timeframe={timeframe}
          onUpdate={(value) => onUpdate?.(alert.uid, value)}
          onClose={() => setAlertUid(null)}
        />
      )}
      {treeOpen && (
        <TreeDialog
          instances={instances}
          onUpdate={(uidValue, value) => onUpdate?.(uidValue, value)}
          onRemove={(uidValue) => onRemove?.(uidValue)}
          onClose={() => setTreeOpen(false)}
        />
      )}
    </div>
  );
}

function Glyph({
  title,
  onClick,
  children,
}: {
  title: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      className="pointer-events-auto rounded-control p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
    >
      {children}
    </button>
  );
}

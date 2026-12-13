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
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { IChartApi } from "lightweight-charts";
import { validateSource } from "../../lib/indicator-plugins/custom-source.ts";
import { loadScript } from "../../sdk/runtime.ts";
import {
  SDK_SCRIPT_ID,
  readScripts,
  runScript,
  saveScript,
  scriptCandles,
  scriptError,
  scriptName,
  subscribeScripts,
} from "../../lib/indicator-plugins/sdk-scripts.ts";
import { rootInstance, type ZOrderMove } from "../../lib/indicator-plugins/instances.ts";
import {
  pushRevision,
  readRevisions,
  type SourceRevision,
} from "../../lib/indicator-plugins/source-revisions.ts";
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
      <span className="flex h-3.5 w-3.5 items-center justify-center opacity-70">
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
        <span className="flex h-3.5 w-3.5 items-center justify-center opacity-70">{icon}</span>
        <span className="flex-1 truncate">{label}</span>
        <ChevronRight className="h-3 w-3 opacity-60" />
      </button>
      <div className="invisible absolute left-full top-0 z-50 min-w-48 rounded border border-border bg-card py-1 shadow-xl group-focus-within/sub:visible group-hover/sub:visible">
        {children}
      </div>
    </div>
  );
}

export function SourceDialog({
  instance,
  onUpdate,
  onClose,
}: {
  instance: IndicatorInstance;
  onUpdate: (patch: Patch) => void;
  onClose: () => void;
}) {
  const plugin = findIndicator(instance.type);
  /** A script runs in the sandbox; a built-in's edited `compute` runs in the page. */
  const isScript = instance.type === SDK_SCRIPT_ID;
  const [text, setText] = useState(
    () =>
      instance.source ??
      (isScript
        ? (readScripts().find((item) => item.id === instance.uid)?.source ?? "")
        : plugin?.compute.toString()) ??
      "",
  );
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [revisions, setRevisions] = useState<SourceRevision[]>(() =>
    isScript || !plugin ? [] : readRevisions(plugin.id),
  );
  const gutterInner = useRef<HTMLDivElement>(null);
  if (!plugin) return null;

  const lines = text.split("\n").length;

  /** A script's own `overlay` flag decides the pane; null means it does not parse. */
  const declaredPane = (source: string): "below" | undefined | null => {
    try {
      return loadScript(source).overlay ? undefined : "below";
    } catch {
      return null;
    }
  };

  const store = () => {
    if (isScript) {
      const pane = declaredPane(text);
      onUpdate(pane === null ? { source: text } : { source: text, pane });
    } else {
      onUpdate({ source: text });
    }
    if (isScript) saveScript({ id: instance.uid, name: scriptName(text, plugin.label), source: text });
    else setRevisions(pushRevision(plugin.id, text));
    setError(null);
    setSaved(true);
  };

  const save = () => {
    if (isScript) {
      store();
      setNotice(null);
      return;
    }
    const check = validateSource(text);
    if (check.error) {
      setError(check.error);
      setNotice(null);
      setSaved(false);
      return;
    }
    store();
    setNotice(null);
  };

  const validate = () => {
    setSaved(false);
    if (!isScript) {
      const check = validateSource(text);
      setError(check.error);
      setNotice(check.error ? null : "The source compiles.");
      return;
    }
    setNotice("Running…");
    void runScript(text, scriptCandles(instance.uid), instance.params).then((result) => {
      const failure = result.ok ? null : (result.error ?? { kind: "runtime", message: "failed" });
      setError(
        failure
          ? `${failure.message}${failure.bar === undefined ? "" : ` (bar ${failure.bar})`}`
          : null,
      );
      setNotice(
        failure
          ? null
          : `Ran on ${scriptCandles(instance.uid).length} bars, ${Object.keys(result.plots).length} plot(s).`,
      );
    });
  };

  const restore = (revision: SourceRevision) => {
    setText(revision.text);
    setError(null);
    setNotice(`Restored the revision from ${new Date(revision.at).toLocaleString()}.`);
    setSaved(false);
  };

  return (
    <Modal title={`${plugin.label} source`} onClose={onClose} full>
      <div className="flex min-h-0 flex-1 flex-col gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={validate}
            className="rounded border border-border px-2 py-1 text-[11px]"
          >
            {isScript ? "Run" : "Validate"}
          </button>
          <button
            type="button"
            onClick={save}
            className="rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground"
          >
            Save
          </button>
          <button
            type="button"
            onClick={() => {
              setText(isScript ? "" : plugin.compute.toString());
              onUpdate({ source: undefined });
              if (isScript) saveScript({ id: instance.uid, name: plugin.label, source: "" });
              setError(null);
              setNotice(isScript ? "Cleared the script." : "Restored the built-in source.");
              setSaved(false);
            }}
            className="rounded border border-border px-2 py-1 text-[11px]"
          >
            Reset
          </button>
          <button
            type="button"
            onClick={() => navigator.clipboard.writeText(text)}
            className="rounded border border-border px-2 py-1 text-[11px]"
          >
            Copy
          </button>
          <span className="text-[11px] text-muted-foreground">
            {saved ? "Saved." : "Tab inserts spaces, Ctrl/Cmd+S saves, Esc closes."}
          </span>
        </div>

        <div className="flex min-h-0 flex-1 gap-2">
          <div className="flex min-h-0 flex-1 flex-col gap-1">
            <div
              data-source-editor
              className="flex min-h-0 flex-1 overflow-hidden rounded border border-border bg-background"
            >
              <div className="w-10 shrink-0 select-none overflow-hidden border-r border-border/40 py-2 pr-2 text-right font-mono text-[11px] leading-5 text-muted-foreground/50">
                <div ref={gutterInner}>
                  {Array.from({ length: lines }, (_, index) => (
                    <div key={index}>{index + 1}</div>
                  ))}
                </div>
              </div>
              <textarea
                ref={undefined}
                value={text}
                onChange={(event) => {
                  setText(event.target.value);
                  setSaved(false);
                  setNotice(null);
                }}
                onScroll={(event) => {
                  if (gutterInner.current) {
                    gutterInner.current.style.transform = `translateY(-${event.currentTarget.scrollTop}px)`;
                  }
                }}
                onKeyDown={(event) => {
                  if (event.key === "Tab") {
                    event.preventDefault();
                    const element = event.currentTarget;
                    const start = element.selectionStart;
                    const end = element.selectionEnd;
                    setText(text.slice(0, start) + "  " + text.slice(end));
                    requestAnimationFrame(() => {
                      element.selectionStart = element.selectionEnd = start + 2;
                    });
                    return;
                  }
                  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
                    event.preventDefault();
                    save();
                  }
                }}
                aria-label="Indicator source"
                spellCheck={false}
                wrap="off"
                className="flex-1 resize-none bg-transparent py-2 pl-2 pr-3 font-mono text-[11px] leading-5 text-foreground outline-none"
              />
            </div>
            <p className="text-[11px] text-muted-foreground">
              Function expression{" "}
              <code>(candles, params, ctx) =&gt; ({"{ series, levels, markers }"})</code>. The
              helpers sma, ema, rsi, macd, bollingerBands, atr, stochastic and vwap are in
              scope.
            </p>
            {error && (
              <p
                data-source-error
                className="whitespace-pre-wrap rounded border border-red-500/40 bg-red-500/10 px-2 py-1 font-mono text-[11px] text-red-300"
              >
                {error}
              </p>
            )}
            {notice && (
              <p data-source-notice className="text-[11px] text-muted-foreground">
                {notice}
              </p>
            )}
          </div>

          <aside className="flex w-52 shrink-0 flex-col overflow-hidden rounded border border-border">
            <div className="border-b border-border px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Versions
            </div>
            <div className="min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1">
              {revisions.length === 0 && (
                <p className="px-1 py-2 text-[11px] text-muted-foreground">
                  Every save keeps a revision.
                </p>
              )}
              {revisions.map((revision) => (
                <button
                  key={revision.at + revision.text.slice(0, 12)}
                  type="button"
                  title="Restore this revision"
                  onClick={() => restore(revision)}
                  className="block w-full truncate rounded px-1.5 py-1 text-left text-[11px] text-muted-foreground hover:bg-secondary hover:text-foreground"
                >
                  {new Date(revision.at).toLocaleString()}
                </button>
              ))}
            </div>
          </aside>
        </div>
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
            className="rounded border border-border bg-secondary px-1 py-0.5 text-foreground"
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
            className="w-24 rounded border border-border bg-secondary px-1 py-0.5 text-right text-foreground"
          />
        </label>
        <label className="flex items-center justify-between gap-2">
          Interval
          <select
            value={interval}
            onChange={(e) => setInterval_(e.target.value)}
            className="rounded border border-border bg-secondary px-1 py-0.5 text-foreground"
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
            className="rounded border border-border bg-secondary px-1 py-0.5 text-foreground"
          />
        </label>
        <label className="flex items-center justify-between gap-2">
          Message
          <input
            value={message}
            onChange={(e) => setMessage(e.target.value)}
            placeholder="optional"
            className="w-40 rounded border border-border bg-secondary px-1 py-0.5 text-foreground"
          />
        </label>
        <p className="text-[10px] text-muted-foreground/70">
          Open-ended when expiration is empty. Alerts evaluate on closed bars.
        </p>
      </div>
      <div className="mt-3 flex justify-end gap-2">
        <button type="button" onClick={onClose} className="rounded border border-border px-2 py-1 text-[11px]">
          Cancel
        </button>
        <button
          type="button"
          onClick={save}
          className="rounded bg-primary px-2 py-1 text-[11px] font-medium text-primary-foreground"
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
              className="flex items-center gap-2 rounded px-1 py-1 text-[11px] hover:bg-secondary"
              style={{ paddingLeft: instance.parentUid ? 20 : 4 }}
            >
              <span className="h-2 w-2 rounded-full" style={{ backgroundColor: config.color }} />
              <span className="flex-1 truncate">{config.label}</span>
              <button
                type="button"
                title="Visibility"
                onClick={() => onUpdate(instance.uid, { visible: instance.visible === false ? undefined : false })}
                className="text-muted-foreground hover:text-foreground"
              >
                {instance.visible === false ? <EyeOff className="h-3 w-3" /> : <Eye className="h-3 w-3" />}
              </button>
              <button
                type="button"
                title="Remove"
                onClick={() => onRemove(instance.uid)}
                className="text-muted-foreground hover:text-foreground"
              >
                <Trash2 className="h-3 w-3" />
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
      className="rounded bg-red-500/15 px-1 text-[9px] font-medium uppercase text-red-400"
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
          "rounded-lg border border-border bg-card p-3 shadow-2xl",
          full
            ? "flex h-[85vh] w-[min(1100px,92vw)] flex-col overflow-hidden"
            : "max-h-[85vh] w-[340px] overflow-y-auto",
        )}
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <h3 className="text-xs font-semibold text-foreground">{title}</h3>
          <button type="button" onClick={onClose} className="text-muted-foreground hover:text-foreground">
            <X className="h-4 w-4" />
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
  onUpdate,
  onRemove,
  onAdd,
  onDuplicate,
  onReorder,
  onOpenSettings,
}: IndicatorLegendsProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const tops = usePaneTops(anchors, chartRef, rootRef);
  // Script runs finish asynchronously; the chip is the only live bit here.
  const [, setScriptsTick] = useState(0);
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

  const renderMenu = (instance: IndicatorInstance) => {
    const intervals = instance.intervals;
    const pin = instance.pinScale ?? "right";
    return (
      <>
        <div className="pointer-events-auto fixed inset-0 z-40" onClick={() => setMenuUid(null)} />
        <div className="pointer-events-auto absolute right-0 top-full z-50 w-52 rounded border border-border bg-card py-1 shadow-xl">
          <MenuItem
            icon={<Bell className="h-3 w-3" />}
            label="Add alert…"
            onClick={() => {
              setAlertUid(instance.uid);
              setMenuUid(null);
            }}
          />
          {onAdd && (
            <SubMenu icon={<ListTree className="h-3 w-3" />} label="Add indicator on indicator">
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
          <SubMenu icon={<MoveVertical className="h-3 w-3" />} label="Visual order">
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
          <SubMenu icon={<Eye className="h-3 w-3" />} label="Visibility on intervals">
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
          <SubMenu icon={<ArrowUp className="h-3 w-3" />} label="Move to">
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
          <SubMenu icon={<Pin className="h-3 w-3" />} label={`Pin to scale (now ${PIN_LABELS[pin]})`}>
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
            icon={<ArrowDown className="h-3 w-3" />}
            label="Move tables to bottom panel"
            hint="This indicator has no data table (yet)"
            disabled
          />
          <div className="my-1 border-t border-border" />
          <MenuItem
            icon={<Code2 className="h-3 w-3" />}
            label="Source code…"
            onClick={() => {
              setSourceUid(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Copy className="h-3 w-3" />}
            label="Copy"
            onClick={() => {
              onDuplicate?.(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<EyeOff className="h-3 w-3" />}
            label="Hide"
            onClick={() => {
              patch(instance.uid, { visible: false });
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Trash2 className="h-3 w-3" />}
            label="Remove"
            onClick={() => {
              onRemove?.(instance.uid);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<ListTree className="h-3 w-3" />}
            label="Object tree"
            onClick={() => {
              setTreeOpen(true);
              setMenuUid(null);
            }}
          />
          <MenuItem
            icon={<Settings className="h-3 w-3" />}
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
                className="pointer-events-auto mt-0.5 rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
              >
                {isCollapsed ? (
                  <ChevronRight className="h-3 w-3" />
                ) : (
                  <ChevronDown className="h-3 w-3" />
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
                        className="group/row pointer-events-auto relative -ml-1 flex h-5 items-center gap-1 whitespace-nowrap rounded px-1.5 text-[11px] hover:bg-secondary/50"
                      >
                        <span
                          className="h-1.5 w-1.5 shrink-0 rounded-full"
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
                        {instance.type === SDK_SCRIPT_ID && <ScriptChip uid={instance.uid} />}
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
                              <EyeOff className="h-3 w-3" />
                            ) : (
                              <Eye className="h-3 w-3" />
                            )}
                          </Glyph>
                          <Glyph title="Settings" onClick={() => onOpenSettings?.(instance.uid)}>
                            <Settings className="h-3 w-3" />
                          </Glyph>
                          <Glyph title="Source code" onClick={() => setSourceUid(instance.uid)}>
                            <Braces className="h-3 w-3" />
                          </Glyph>
                          <Glyph title="Remove" onClick={() => onRemove?.(instance.uid)}>
                            <Trash2 className="h-3 w-3" />
                          </Glyph>
                          <Glyph
                            title="More"
                            onClick={() => setMenuUid(open ? null : instance.uid)}
                          >
                            <MoreHorizontal className="h-3 w-3" />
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
      className="pointer-events-auto rounded p-0.5 text-muted-foreground hover:bg-secondary hover:text-foreground"
    >
      {children}
    </button>
  );
}

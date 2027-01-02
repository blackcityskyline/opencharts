import { TOKENS } from "../../styles/tokens.ts";
import { useEffect, useState } from "react";
import { X } from "lucide-react";
import { findIndicatorConfig } from "../../lib/indicator-plugins/registry.ts";
import {
  SDK_SCRIPT_ID,
  requestScriptMeta,
  scriptInstanceSource,
  scriptMeta,
  scriptObjects,
  scriptParamSpecs,
  scriptStyleSpecs,
  subscribeScripts,
} from "../../lib/indicator-plugins/sdk-scripts.ts";
import { styleValue, withStyleValue } from "../../lib/indicator-plugins/style.ts";
import {
  applyPresetParams,
  removeIndicatorPreset,
  saveIndicatorPreset,
  setDefaultIndicatorPreset,
  useIndicatorTemplates,
} from "../../lib/indicator-plugins/templates.ts";
import type {
  DrawingOverride,
  IndicatorInstance,
  ObjectOverrides,
  ParamSpec,
  StyleSpec,
} from "../../lib/indicator-plugins/types.ts";
import { ParamInput } from "./IndicatorMenu.tsx";

const WIDTHS = [1, 2, 3, 4] as const;
const LINE_STYLES = ["solid", "dotted", "dashed"] as const;

/** `#rrggbb` for the native colour input; plugin defaults may carry alpha. */
function hex(value: string | number): string {
  const text = String(value);
  return /^#[0-9a-f]{6}/i.test(text) ? text.slice(0, 7) : TOKENS.fallback;
}

/**
 * Indicator settings as a floating panel over the chart.
 *
 * Both entry points — the Indicators dropdown and a legend row — open this,
 * so editing never shrinks a menu or covers the plot with a page-sized modal.
 * Inputs and Style are tabs, and every plugin paints through the same style
 * schema, so a script and a builtin always offer the same controls.
 */
export function IndicatorSettingsPanel({
  instance,
  onUpdate,
  onClose,
}: {
  instance: IndicatorInstance;
  onUpdate: (patch: Partial<Omit<IndicatorInstance, "uid" | "type">>) => void;
  onClose: () => void;
}) {
  const config = findIndicatorConfig(instance.type);
  const activeSource = scriptInstanceSource(instance);
  const isScript = instance.type === SDK_SCRIPT_ID || activeSource !== undefined;
  const source = activeSource ?? "";
  const [, setTick] = useState(0);
  useEffect(() => subscribeScripts(() => setTick((n) => n + 1)), []);
  useEffect(() => {
    if (isScript) requestScriptMeta(source);
  }, [isScript, source]);
  const [tab, setTab] = useState<"inputs" | "style">("inputs");
  const templates = useIndicatorTemplates();
  const [presetName, setPresetName] = useState("");
  if (!config) return null;
  const presets = templates.presets.filter((preset) => preset.indicator === instance.type);

  const meta = isScript ? scriptMeta(source) : undefined;
  const paramSpecs: ParamSpec[] = isScript ? scriptParamSpecs(meta) : config.params;
  const styleSpecs = isScript && meta ? scriptStyleSpecs(meta) : config.style;
  const active = tab === "style" && styleSpecs.length > 0 ? "style" : "inputs";

  const renderParams = () => {
    if (paramSpecs.length === 0) {
      return <p className="text-[11px] text-muted-foreground">No inputs.</p>;
    }
    const groups = new Map<string, ParamSpec[]>();
    for (const spec of paramSpecs) {
      const key = spec.group ?? "";
      const list = groups.get(key) ?? [];
      list.push(spec);
      groups.set(key, list);
    }
    return (
      <div className="space-y-1.5">
        {[...groups.entries()].map(([group, specs]) => (
          <div key={group} className="space-y-1">
            {group && (
              <p className="text-[10px] font-medium uppercase tracking-wide text-muted-foreground">
                {group}
              </p>
            )}
            {specs.map((spec) => (
              <ParamInput
                key={spec.key}
                spec={spec}
                value={instance.params[spec.key] ?? spec.default}
                onChange={(value) =>
                  onUpdate({ params: { ...instance.params, [spec.key]: value } })
                }
              />
            ))}
          </div>
        ))}
      </div>
    );
  };

  const control = (spec: StyleSpec) => {
    const value = styleValue(instance.style, spec);
    const set = (next: string | number) =>
      onUpdate({ style: withStyleValue(instance.style, spec, next) });
    if (spec.kind === "color") {
      return (
        <label
          key={spec.label}
          className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground"
        >
          {spec.label}
          <span className="flex items-center gap-1">
            <span className="font-mono text-[10px] text-foreground/70">{hex(value)}</span>
            <input
              type="color"
              value={hex(value)}
              onChange={(event) => set(event.target.value)}
              aria-label={spec.label}
              className="h-5 w-7 cursor-pointer rounded-control border border-outline bg-secondary p-0"
            />
          </span>
        </label>
      );
    }
    if (spec.kind === "visible") {
      return (
        <label
          key={spec.label}
          className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground"
        >
          {spec.label}
          <input
            type="checkbox"
            aria-label={spec.label}
            checked={Number(value) !== 0}
            onChange={(event) => set(event.target.checked ? 1 : 0)}
            className="accent-primary"
          />
        </label>
      );
    }
    if (spec.kind === "width") {
      return (
        <label
          key={spec.label}
          className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground"
        >
          {spec.label}
          <select
            value={Number(value)}
            onChange={(event) => set(Number(event.target.value))}
            aria-label={spec.label}
            className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-[11px] text-foreground"
          >
            {WIDTHS.map((width) => (
              <option key={width} value={width}>
                {width}px
              </option>
            ))}
          </select>
        </label>
      );
    }
    return (
      <label
        key={spec.label}
        className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground"
      >
        {spec.label}
        <select
          value={String(value)}
          onChange={(event) => set(event.target.value)}
          aria-label={spec.label}
          className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-[11px] text-foreground"
        >
          {LINE_STYLES.map((lineStyle) => (
            <option key={lineStyle} value={lineStyle}>
              {lineStyle}
            </option>
          ))}
        </select>
      </label>
    );
  };

  const renderObjects = () => {
    const objects = scriptObjects(instance.uid);
    if (objects.length === 0) return null;
    const setOverride = (id: string, next: DrawingOverride | undefined) => {
      const objects: ObjectOverrides = { ...(instance.objects ?? {}) };
      if (next && (next.color !== undefined || next.hidden !== undefined)) objects[id] = next;
      else delete objects[id];
      onUpdate({ objects });
    };
    return (
      <div className="space-y-1 border-t border-outline pt-1.5">
        <p className="text-[10px] font-medium uppercase tracking-wide text-muted-foreground">
          Objects
        </p>
        {objects.map((object) => {
          const override = instance.objects?.[object.id] ?? {};
          const color = override.color ?? object.color ?? TOKENS.fallback;
          return (
            <div key={object.id} className="flex items-center gap-2 text-[11px] text-muted-foreground">
              <span className="flex-1 truncate font-mono text-[10px]" title={`${object.kind} ${object.id}`}>
                {object.kind} {object.id}
              </span>
              <input
                type="color"
                aria-label={`${object.kind} ${object.id} colour`}
                value={hex(color)}
                onChange={(event) =>
                  setOverride(object.id, { ...override, color: event.target.value })
                }
                className="h-5 w-7 cursor-pointer rounded-control border border-outline bg-secondary p-0"
              />
              <input
                type="checkbox"
                aria-label={`${object.kind} ${object.id} visible`}
                checked={override.hidden !== true}
                onChange={(event) =>
                  setOverride(object.id, { ...override, hidden: !event.target.checked })
                }
                className="accent-primary"
              />
            </div>
          );
        })}
      </div>
    );
  };

  return (
    <div
      data-indicator-settings
      className="pointer-events-auto absolute right-3 top-3 z-50 w-72 rounded-panel border border-outline bg-card p-3 shadow-2xl"
    >
      <div className="mb-2 flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold text-foreground">{config.label}</h3>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close indicator settings"
          className="text-muted-foreground hover:text-foreground"
        >
          <X className="icon-md" />
        </button>
      </div>

      <div className="space-y-2">
        {config.pane !== "overlay" && (
          <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
            Pane
            <select
              value={instance.pane ?? config.pane}
              onChange={(event) => onUpdate({ pane: event.target.value as "above" | "below" })}
              className="rounded-control border border-outline bg-secondary px-1 py-0.5 text-[11px] text-foreground"
            >
              <option value="above">Above chart</option>
              <option value="below">Below chart</option>
            </select>
          </label>
        )}
        <label className="flex items-center gap-2 text-[11px] text-muted-foreground">
          <input
            type="checkbox"
            checked={instance.visible !== false}
            onChange={(event) => onUpdate({ visible: event.target.checked ? undefined : false })}
            className="accent-primary"
          />
          Visible
        </label>

        <div className="flex gap-1 border-b border-outline pb-1">
          {(["inputs", "style"] as const).map((name) => (
            <button
              key={name}
              type="button"
              onClick={() => setTab(name)}
              disabled={name === "style" && styleSpecs.length === 0}
              aria-pressed={active === name}
              className={
                active === name
                  ? "rounded-control px-2 py-0.5 text-[11px] font-medium text-foreground"
                  : "rounded-control px-2 py-0.5 text-[11px] text-muted-foreground hover:text-foreground disabled:opacity-40"
              }
            >
              {name === "inputs" ? "Inputs" : "Style"}
            </button>
          ))}
        </div>

        {active === "inputs" ? (
          <>
            {renderParams()}
            <div className="space-y-1 border-t border-outline pt-1.5" data-indicator-presets>
              <p className="text-[10px] font-medium uppercase tracking-wide text-muted-foreground">
                Presets
              </p>
              {presets.map((preset) => (
                <div key={preset.id} className="flex items-center gap-1 text-[11px]">
                  <button
                    type="button"
                    title={`Apply preset ${preset.name}`}
                    onClick={() =>
                      onUpdate({
                        params: applyPresetParams(instance.type, instance.params, preset.params),
                      })
                    }
                    className="min-w-0 flex-1 truncate rounded-control border border-outline px-1.5 py-0.5 text-left hover:bg-secondary"
                  >
                    {preset.name}
                  </button>
                  <input
                    type="radio"
                    aria-label={`Default preset ${preset.name}`}
                    name={`indicator-default-${instance.type}`}
                    checked={preset.isDefault === true}
                    onChange={() => setDefaultIndicatorPreset(preset.id)}
                    className="accent-primary"
                  />
                  <button
                    type="button"
                    aria-label={`Delete preset ${preset.name}`}
                    onClick={() => removeIndicatorPreset(preset.id)}
                    className="rounded-control px-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    ×
                  </button>
                </div>
              ))}
              <div className="flex items-center gap-1">
                <input
                  aria-label="Preset name"
                  value={presetName}
                  onChange={(event) => setPresetName(event.target.value)}
                  placeholder="Preset name"
                  className="min-w-0 flex-1 rounded-control border border-outline bg-secondary px-1 py-0.5 text-[11px] text-foreground"
                />
                <button
                  type="button"
                  disabled={presetName.trim() === ""}
                  onClick={() => {
                    saveIndicatorPreset(presetName.trim(), instance.type, instance.params);
                    setPresetName("");
                  }}
                  className="rounded-control border border-outline px-1.5 py-0.5 text-[11px] hover:bg-secondary disabled:opacity-40"
                >
                  Save preset
                </button>
              </div>
            </div>
          </>
        ) : (
          <div className="max-h-64 space-y-1.5 overflow-y-auto">
            {styleSpecs.map(control)}
            {isScript && renderObjects()}
          </div>
        )}
      </div>
    </div>
  );
}

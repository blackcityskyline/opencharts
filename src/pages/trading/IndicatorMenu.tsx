import { Settings2, X } from "lucide-react";
import { useState } from "react";
import {
  INDICATOR_REGISTRY,
  type IndicatorConfig,
  type IndicatorType,
} from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance, ParamSpec } from "../../lib/indicator-plugins/types.ts";
import { cn } from "../../lib/utils.ts";

/**
 * The Indicators dropdown: add or remove a plugin, and edit the settings of
 * every placed instance. Settings are generated from the plugin's `params`
 * descriptors, so a new setting needs no UI code.
 */

export interface IndicatorMenuProps {
  instances: IndicatorInstance[];
  onToggle: (type: IndicatorType) => void;
  onRemove: (uid: string) => void;
  onUpdateParams: (uid: string, patch: Record<string, number>) => void;
  onUpdatePane: (uid: string, pane: "above" | "below") => void;
  /** Which way the menu opens; the bottom tool row opens upward. */
  placement?: "down" | "up";
}

export function ParamInput({
  spec,
  value,
  onChange,
}: {
  spec: ParamSpec;
  value: number;
  onChange: (value: number) => void;
}) {
  if (spec.kind === "boolean") {
    return (
      <label className="flex items-center gap-2 text-[11px] text-muted-foreground">
        <input
          type="checkbox"
          checked={value !== 0}
          onChange={(e) => onChange(e.target.checked ? 1 : 0)}
          className="accent-primary"
        />
        {spec.label}
      </label>
    );
  }

  if (spec.kind === "select") {
    return (
      <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        {spec.label}
        <select
          value={value}
          onChange={(e) => onChange(Number(e.target.value))}
          className="bg-secondary border border-border rounded px-1 py-0.5 text-[11px] text-foreground"
        >
          {(spec.options ?? []).map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      </label>
    );
  }

  return (
    <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
      {spec.label}
      <input
        type="number"
        value={value}
        min={spec.min}
        max={spec.max}
        step={spec.step ?? 1}
        onChange={(e) => {
          const next = Number(e.target.value);
          if (Number.isFinite(next)) onChange(next);
        }}
        className="w-20 bg-secondary border border-border rounded px-1 py-0.5 text-[11px] text-foreground"
      />
    </label>
  );
}

function InstanceSettings({
  instance,
  config,
  onUpdateParams,
}: {
  instance: IndicatorInstance;
  config: IndicatorConfig;
  onUpdateParams: (uid: string, patch: Record<string, number>) => void;
}) {
  if (config.params.length === 0) {
    return <p className="px-2 py-1 text-[11px] text-muted-foreground">No settings.</p>;
  }
  return (
    <div className="space-y-1.5 px-2 py-2">
      {config.params.map((spec) => (
        <ParamInput
          key={spec.key}
          spec={spec}
          value={instance.params[spec.key] ?? spec.default}
          onChange={(value) => onUpdateParams(instance.uid, { [spec.key]: value })}
        />
      ))}
    </div>
  );
}

export function IndicatorMenu({
  instances,
  onToggle,
  onRemove,
  onUpdateParams,
  onUpdatePane,
  placement = "down",
}: IndicatorMenuProps) {
  const [openSettings, setOpenSettings] = useState<string | null>(null);

  return (
    <div
      className={cn(
        "absolute z-50 w-72 overflow-y-auto bg-card border border-border rounded-lg shadow-xl p-2 space-y-0.5",
        // Upward menus must fit the space above the bottom bar.
        placement === "up"
          ? "bottom-full right-0 mb-1 max-h-[60vh]"
          : "top-full left-0 mt-1 max-h-[70vh]",
      )}
    >
      <p className="px-2 pb-1 text-[10px] uppercase tracking-wide text-muted-foreground">Add</p>
      {INDICATOR_REGISTRY.map((ind) => {
        const active = instances.some((i) => i.type === ind.type);
        return (
          <button
            key={ind.type}
            onClick={() => onToggle(ind.type)}
            className={cn(
              "w-full flex items-center gap-2 px-2 py-1.5 rounded text-sm hover:bg-secondary text-left",
              active && "bg-secondary",
            )}
          >
            <span
              className="w-2 h-2 rounded-full shrink-0"
              style={{ backgroundColor: ind.color }}
            />
            <span className="flex-1 truncate">{ind.label}</span>
            <span className="text-[10px] text-muted-foreground">{ind.pane}</span>
          </button>
        );
      })}

      {instances.length > 0 && (
        <>
          <p className="px-2 pt-2 pb-1 text-[10px] uppercase tracking-wide text-muted-foreground">
            On chart
          </p>
          {instances.map((instance) => {
            const config = INDICATOR_REGISTRY.find((c) => c.type === instance.type);
            if (!config) return null;
            const open = openSettings === instance.uid;
            return (
              <div key={instance.uid} className="rounded border border-border/50">
                <div className="flex items-center gap-2 px-2 py-1.5">
                  <span
                    className="w-2 h-2 rounded-full shrink-0"
                    style={{ backgroundColor: config.color }}
                  />
                  <span className="flex-1 truncate text-sm">{config.label}</span>
                  {config.pane !== "overlay" && (
                    <button
                      title={`Move ${instance.pane === "above" ? "below" : "above"} the chart`}
                      onClick={() =>
                        onUpdatePane(instance.uid, instance.pane === "above" ? "below" : "above")
                      }
                      className="px-1 rounded text-[10px] text-muted-foreground hover:bg-secondary hover:text-foreground"
                    >
                      {instance.pane ?? config.pane}
                    </button>
                  )}
                  <button
                    title="Settings"
                    onClick={() => setOpenSettings(open ? null : instance.uid)}
                    className={cn(
                      "p-0.5 rounded hover:bg-secondary",
                      open ? "text-primary" : "text-muted-foreground",
                    )}
                  >
                    <Settings2 className="h-3.5 w-3.5" />
                  </button>
                  <button
                    title="Remove"
                    onClick={() => onRemove(instance.uid)}
                    className="p-0.5 rounded text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
                {open && (
                  <InstanceSettings
                    instance={instance}
                    config={config}
                    onUpdateParams={onUpdateParams}
                  />
                )}
              </div>
            );
          })}
        </>
      )}
    </div>
  );
}

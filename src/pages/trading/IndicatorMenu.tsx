import { useState } from "react";
import { Settings2, X } from "lucide-react";
import {
  INDICATOR_REGISTRY,
  type IndicatorType,
} from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance, ParamSpec, ParamValue } from "../../lib/indicator-plugins/types.ts";
import {
  applySetToInstances,
  removeIndicatorSet,
  saveIndicatorSet,
  useIndicatorTemplates,
} from "../../lib/indicator-plugins/templates.ts";
import { cn } from "../../lib/utils.ts";
import { TOKENS } from "../../styles/tokens.ts";

/**
 * The Indicators dropdown: add or remove a plugin, and edit the settings of
 * every placed instance. Settings are generated from the plugin's `params`
 * descriptors, so a new setting needs no UI code.
 */

export interface IndicatorMenuProps {
  instances: IndicatorInstance[];
  onToggle: (type: IndicatorType) => void;
  onRemove: (uid: string) => void;
  onUpdatePane: (uid: string, pane: "above" | "below") => void;
  /** Open the floating settings panel over the chart instead of inlining it. */
  onOpenSettings?: (uid: string) => void;
  /** Which way the menu opens; the bottom tool row opens upward. */
  placement?: "down" | "up";
  /** Replace the chart's indicators after applying a set. */
  onSetIndicators?: (instances: IndicatorInstance[]) => void;
  /** Render as a block inside a grouped toolbar dropdown, not as a popover. */
  inline?: boolean;
}

export function ParamInput({
  spec,
  value,
  onChange,
}: {
  spec: ParamSpec;
  value: ParamValue;
  onChange: (value: ParamValue) => void;
}) {
  if (spec.kind === "boolean") {
    const checked = typeof value === "boolean" ? value : value !== 0;
    const booleanStored = typeof spec.default === "boolean";
    return (
      <label className="flex items-center gap-2 text-[11px] text-muted-foreground">
        <input
          type="checkbox"
          aria-label={spec.label}
          checked={checked}
          onChange={(e) => onChange(booleanStored ? e.target.checked : e.target.checked ? 1 : 0)}
          className="accent-primary"
        />
        {spec.label}
      </label>
    );
  }

  if (spec.kind === "select" || spec.kind === "source" || spec.kind === "timeframe") {
    return (
      <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        {spec.label}
        <select
          aria-label={spec.label}
          value={String(value)}
          onChange={(e) => {
            const chosen = spec.options?.find((option) => String(option.value) === e.target.value);
            if (chosen) onChange(chosen.value);
            else if (spec.kind === "select") onChange(Number(e.target.value));
          }}
          className="bg-secondary border border-outline rounded-control px-1 py-0.5 text-[11px] text-foreground"
        >
          {(spec.options ?? []).map((o) => (
            <option key={String(o.value)} value={String(o.value)}>
              {o.label}
            </option>
          ))}
        </select>
      </label>
    );
  }

  if (spec.kind === "color") {
    const text = String(value);
    const color = /^#[0-9a-f]{6}/i.test(text) ? text.slice(0, 7) : TOKENS.fallback;
    return (
      <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        {spec.label}
        <input
          type="color"
          aria-label={spec.label}
          value={color}
          onChange={(e) => onChange(e.target.value)}
          className="h-5 w-7 cursor-pointer rounded-control border border-outline bg-secondary p-0"
        />
      </label>
    );
  }

  if (spec.kind === "string") {
    return (
      <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        {spec.label}
        <input
          type="text"
          aria-label={spec.label}
          value={String(value ?? "")}
          onChange={(e) => onChange(e.target.value)}
          className="w-28 bg-secondary border border-outline rounded-control px-1 py-0.5 text-[11px] text-foreground"
        />
      </label>
    );
  }

  return (
    <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
      {spec.label}
      <input
        type="number"
        aria-label={spec.label}
        value={typeof value === "number" ? value : Number(value) || 0}
        min={spec.min}
        max={spec.max}
        step={spec.step ?? 1}
        onChange={(e) => {
          const next = Number(e.target.value);
          if (Number.isFinite(next)) onChange(next);
        }}
        className="w-20 bg-secondary border border-outline rounded-control px-1 py-0.5 text-[11px] text-foreground"
      />
    </label>
  );
}
export function IndicatorMenu({
  instances,
  onToggle,
  onRemove,
  onUpdatePane,
  onOpenSettings,
  placement = "down",
  onSetIndicators,
  inline = false,
}: IndicatorMenuProps) {
  const templates = useIndicatorTemplates();
  const [setName, setSetName] = useState("");
  return (
    <div
      className={
        inline
          ? "space-y-0.5 p-1"
          : cn(
              "absolute z-50 w-72 overflow-y-auto bg-card border border-outline rounded-panel shadow-xl p-2 space-y-0.5",
              // Upward menus must fit the space above the bottom bar.
              placement === "up"
                ? "bottom-full right-0 mb-1 max-h-[60vh]"
                : "top-full left-0 mt-1 max-h-[70vh]",
            )
      }
    >
      <p className="px-2 pb-1 text-[10px] uppercase tracking-wide text-muted-foreground">Add</p>
      {INDICATOR_REGISTRY.map((ind) => {
        const active = instances.some((i) => i.type === ind.type);
        return (
          <button
            key={ind.type}
            type="button"
            role="menuitem"
            onClick={() => onToggle(ind.type)}
            className={cn(
              "w-full flex items-center gap-2 px-2 py-1.5 rounded-control text-sm hover:bg-secondary text-left",
              active && "bg-secondary",
            )}
          >
            <span
              className="w-2 h-2 rounded-pill shrink-0"
              style={{ backgroundColor: ind.color }}
            />
            <span className="flex-1 truncate">{ind.label}</span>
            <span className="text-[10px] text-muted-foreground">{ind.pane}</span>
          </button>
        );
      })}

      {onSetIndicators && (
        <div className="border-t border-outline pt-1" data-indicator-sets>
          <p className="px-2 pb-1 text-[10px] uppercase tracking-wide text-muted-foreground">Sets</p>
          {templates.sets.map((set) => (
            <div key={set.id} className="flex items-center gap-1 px-1">
              <button
                type="button"
                title={`Apply set ${set.name}`}
                onClick={() => onSetIndicators(applySetToInstances(instances, set))}
                className="min-w-0 flex-1 truncate rounded-control px-1 py-1 text-left text-sm hover:bg-secondary"
              >
                {set.name}
              </button>
              <button
                type="button"
                aria-label={`Delete set ${set.name}`}
                onClick={() => removeIndicatorSet(set.id)}
                className="rounded-control px-1 text-muted-foreground hover:bg-secondary hover:text-foreground"
              >
                ×
              </button>
            </div>
          ))}
          <div className="flex items-center gap-1 px-1 pt-1">
            <input
              aria-label="Set name"
              value={setName}
              onChange={(event) => setSetName(event.target.value)}
              placeholder="Set name"
              className="min-w-0 flex-1 rounded-control border border-outline bg-secondary px-1 py-0.5 text-[11px] text-foreground"
            />
            <button
              type="button"
              disabled={setName.trim() === "" || instances.length === 0}
              onClick={() => {
                saveIndicatorSet(setName.trim(), instances);
                setSetName("");
              }}
              className="rounded-control border border-outline px-1.5 py-0.5 text-[11px] hover:bg-secondary disabled:opacity-40"
            >
              Save set
            </button>
          </div>
        </div>
      )}

      {instances.length > 0 && (
        <>
          <p className="px-2 pt-2 pb-1 text-[10px] uppercase tracking-wide text-muted-foreground">
            On chart
          </p>
          {instances.map((instance) => {
            const config = INDICATOR_REGISTRY.find((c) => c.type === instance.type);
            if (!config) return null;
            return (
              <div key={instance.uid} className="rounded-control border border-outline">
                <div className="flex items-center gap-2 px-2 py-1.5">
                  <span
                    className="w-2 h-2 rounded-pill shrink-0"
                    style={{ backgroundColor: config.color }}
                  />
                  <span className="flex-1 truncate text-sm">{config.label}</span>
                  {config.pane !== "overlay" && (
                    <button
                      title={`Move ${instance.pane === "above" ? "below" : "above"} the chart`}
                      onClick={() =>
                        onUpdatePane(instance.uid, instance.pane === "above" ? "below" : "above")
                      }
                      className="px-1 rounded-control text-[10px] text-muted-foreground hover:bg-secondary hover:text-foreground"
                    >
                      {instance.pane ?? config.pane}
                    </button>
                  )}
                  <button
                    title="Settings"
                    onClick={() => onOpenSettings?.(instance.uid)}
                    className="p-0.5 rounded-control text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    <Settings2 className="icon-sm" />
                  </button>
                  <button
                    title="Remove"
                    onClick={() => onRemove(instance.uid)}
                    className="p-0.5 rounded-control text-muted-foreground hover:bg-secondary hover:text-foreground"
                  >
                    <X className="icon-sm" />
                  </button>
                </div>
              </div>
            );
          })}
        </>
      )}
    </div>
  );
}

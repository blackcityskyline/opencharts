import { X } from "lucide-react";
import { findIndicatorConfig } from "../../lib/indicator-plugins/registry.ts";
import type { IndicatorInstance } from "../../lib/indicator-plugins/types.ts";
import { ParamInput } from "./IndicatorMenu.tsx";

/**
 * Indicator settings as a floating panel over the chart.
 *
 * Both entry points — the Indicators dropdown and a legend row — open this,
 * so editing never shrinks a menu or covers the plot with a page-sized modal.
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
  if (!config) return null;

  return (
    <div
      data-indicator-settings
      className="pointer-events-auto absolute right-3 top-3 z-50 w-72 rounded-lg border border-border bg-card p-3 shadow-2xl"
    >
      <div className="mb-2 flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold text-foreground">{config.label}</h3>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close indicator settings"
          className="text-muted-foreground hover:text-foreground"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="space-y-2">
        {config.pane !== "overlay" && (
          <label className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
            Pane
            <select
              value={instance.pane ?? config.pane}
              onChange={(event) => onUpdate({ pane: event.target.value as "above" | "below" })}
              className="rounded border border-border bg-secondary px-1 py-0.5 text-[11px] text-foreground"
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
        {config.params.length === 0 ? (
          <p className="text-[11px] text-muted-foreground">No settings.</p>
        ) : (
          config.params.map((spec) => (
            <ParamInput
              key={spec.key}
              spec={spec}
              value={instance.params[spec.key] ?? spec.default}
              onChange={(value) =>
                onUpdate({ params: { ...instance.params, [spec.key]: value } })
              }
            />
          ))
        )}
      </div>
    </div>
  );
}

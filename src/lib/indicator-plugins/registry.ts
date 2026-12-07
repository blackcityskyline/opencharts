import { BUILTIN_INDICATORS } from "./builtins.ts";
import { SDK_SCRIPT_PLUGIN } from "./sdk-scripts.ts";
import { TRADING_TOOLS_INDICATORS } from "./trading-tools.ts";
import { defaultsFor, type IndicatorPlugin, type ParamSpec, type StyleSpec } from "./types.ts";

/**
 * Every indicator the terminal can render.
 *
 * Adding one: write an `IndicatorPlugin` and append it here. The id is what
 * chart templates persist, so never rename an existing entry.
 */
export const INDICATOR_PLUGINS = [
  ...BUILTIN_INDICATORS,
  ...TRADING_TOOLS_INDICATORS,
  SDK_SCRIPT_PLUGIN,
] as const;

/** Union inferred from the registry — no separate list to keep in sync. */
export type IndicatorType = (typeof INDICATOR_PLUGINS)[number]["id"];

/** Registry shape the toolbar renders. */
export interface IndicatorConfig {
  type: IndicatorType;
  label: string;
  pane: IndicatorPlugin["pane"];
  params: ParamSpec[];
  defaultParams: Record<string, number>;
  style: StyleSpec[];
  color: string;
}

export const INDICATOR_REGISTRY: IndicatorConfig[] = INDICATOR_PLUGINS.map((p) => ({
  type: p.id,
  label: p.label,
  pane: p.pane,
  params: p.params,
  defaultParams: defaultsFor(p),
  style: p.style ?? [],
  color: p.color,
}));

export function findIndicator(id: string): IndicatorPlugin | undefined {
  return INDICATOR_PLUGINS.find((p) => p.id === id);
}

export function findIndicatorConfig(id: string): IndicatorConfig | undefined {
  return INDICATOR_REGISTRY.find((p) => p.type === id);
}

import { BUILTIN_INDICATORS } from "./builtins.ts";
import { TRADING_TOOLS_INDICATORS } from "./trading-tools.ts";
import type { IndicatorPlugin } from "./types.ts";

/**
 * Every indicator the terminal can render.
 *
 * Adding one: write an `IndicatorPlugin` and append it here. The id is what
 * chart templates persist, so never rename an existing entry.
 */
export const INDICATOR_PLUGINS = [...BUILTIN_INDICATORS, ...TRADING_TOOLS_INDICATORS] as const;

/** Union inferred from the registry — no separate list to keep in sync. */
export type IndicatorType = (typeof INDICATOR_PLUGINS)[number]["id"];

/** Registry shape the toolbar already renders. */
export interface IndicatorConfig {
  type: IndicatorType;
  label: string;
  pane: IndicatorPlugin["pane"];
  defaultParams: Record<string, number>;
  color: string;
}

export const INDICATOR_REGISTRY: IndicatorConfig[] = INDICATOR_PLUGINS.map((p) => ({
  type: p.id as IndicatorType,
  label: p.label,
  pane: p.pane,
  defaultParams: p.defaultParams,
  color: p.color,
}));

export function findIndicator(id: string): IndicatorPlugin | undefined {
  return INDICATOR_PLUGINS.find((p) => p.id === id);
}

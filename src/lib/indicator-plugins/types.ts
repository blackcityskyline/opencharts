import type { CandleData, IndicatorPoint } from "../indicators.ts";

/**
 * The indicator plugin contract.
 *
 * A plugin is data (id, pane, settings) plus one pure `compute`, and the
 * renderer knows nothing about any particular indicator. Adding one means
 * writing a `compute`, describing its settings, and appending it to
 * `INDICATOR_PLUGINS` — no union, no switch, no chart code.
 *
 * `compute` must be pure and cheap: it runs on every chart data change.
 */

export type IndicatorPane = "overlay" | "below" | "above";

export type LineStyleName = "solid" | "dotted" | "dashed";

/** One editing control in the indicator's settings panel. */
export interface ParamSpec {
  key: string;
  label: string;
  kind: "number" | "boolean" | "select";
  /** Numbers only. Booleans are stored as 1/0 so params stay `number`. */
  default: number;
  min?: number;
  max?: number;
  step?: number;
  /** Selects only; the default must be one of the values. */
  options?: Array<{ value: number; label: string }>;
}

/** One line or histogram the renderer creates on the chart. */
export interface SeriesSpec {
  /** Stable within a plugin; the renderer matches series by key. */
  key: string;
  kind: "line" | "histogram";
  points: IndicatorPoint[];
  /** Price-scale id. `"right"` for overlays; one id per indicator-pane otherwise. */
  scale: string;
  color?: string;
  /** Per-point colour, for sign-aware histograms. */
  colorFor?: (value: number) => string;
  lineWidth?: number;
  lineStyle?: LineStyleName;
  /** Horizontal reference levels (RSI 70/30) drawn on this series' scale. */
  levels?: LevelSpec[];
}

/** A horizontal level on the price scale (previous highs/lows, opens). */
export interface LevelSpec {
  price: number;
  color: string;
  title?: string;
  lineStyle?: LineStyleName;
}

/** A chart marker, drawn on the candle series. */
export interface MarkerSpec {
  time: number;
  position: "aboveBar" | "belowBar";
  shape: "circle" | "arrowUp" | "arrowDown" | "square";
  color: string;
  text?: string;
  size?: number;
}

export interface IndicatorOutput {
  series?: SeriesSpec[];
  levels?: LevelSpec[];
  markers?: MarkerSpec[];
}

export interface IndicatorContext {
  isDark: boolean;
  /** Theme up/down colours, for sign-aware fills and markers. */
  colors: { up: string; down: string };
}

export interface IndicatorPlugin {
  /** Persisted in chart templates; never rename an existing id. */
  id: string;
  label: string;
  pane: IndicatorPane;
  /** Colour of the menu dot and the primary series. */
  color: string;
  /** Editable settings, in display order. */
  params: ParamSpec[];
  compute(
    candles: CandleData[],
    params: Record<string, number>,
    ctx: IndicatorContext,
  ): IndicatorOutput;
}

/**
 * One placed indicator: the same plugin can sit on the chart twice with
 * different settings, so the instance — not the type — owns the params.
 */
export interface IndicatorInstance {
  /** Stable for the lifetime of the instance; the renderer keys series by it. */
  uid: string;
  type: string;
  params: Record<string, number>;
  /** A pane plugin can sit above the price pane instead of under it. */
  pane?: "below" | "above";
}

export function defaultsFor(plugin: IndicatorPlugin): Record<string, number> {
  return Object.fromEntries(plugin.params.map((p) => [p.key, p.default]));
}

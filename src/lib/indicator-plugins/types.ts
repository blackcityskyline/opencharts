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

/** What a style control paints. */
export type StyleTarget = "series" | "levels" | "markers";

/**
 * One paint control in the indicator's Style tab. Every plugin declares its
 * look with the same three kinds, so a script and a builtin render the same
 * controls and the renderer resolves them the same way.
 */
export interface StyleSpec {
  target: StyleTarget;
  /** `SeriesSpec.key` for `target: "series"`; ignored for levels and markers. */
  series?: string;
  kind: "color" | "width" | "lineStyle";
  label: string;
  default: string | number;
}

/** Colour, width and dash of one plotted series. */
export interface SeriesLook {
  color?: string;
  lineWidth?: number;
  lineStyle?: LineStyleName;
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
  /** Instance being computed; set per call, absent in plugin unit tests. */
  uid?: string;
  /** The instance's edited source, when it has one. */
  source?: string;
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
  /** Paint controls, in display order. Absent means the plugin has no Style tab. */
  style?: StyleSpec[];
  compute(
    candles: CandleData[],
    params: Record<string, number>,
    ctx: IndicatorContext,
  ): IndicatorOutput;
}

/** Which intervals show the indicator. `base` is the interval it was set on. */
export type IntervalMode = "all" | "currentAndAbove" | "currentAndBelow" | "currentOnly";

/** Where a pane indicator's price scale lives. `none` hides the scale. */
export type PinScale = "right" | "newRight" | "newLeft" | "none";

export type AlertCondition = "crossingUp" | "crossingDown" | "greater" | "less";

/** One alert on an indicator's first series. Mirrors TradingView's fields. */
export interface IndicatorAlert {
  id: string;
  condition: AlertCondition;
  value: number;
  /** Interval the alert evaluates on; the alert is idle elsewhere. */
  interval: string;
  /** Epoch ms, or null for open-ended. */
  expiration: number | null;
  message: string;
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
  /** Style overrides, keyed by `styleKey(spec)`; absent means the plugin defaults. */
  style?: Record<string, string | number>;
  /** A pane plugin can sit above the price pane instead of under it. */
  pane?: "below" | "above";
  /** Absent means visible. */
  visible?: boolean;
  /** Child instances share their root parent's pane, TradingView-style. */
  parentUid?: string;
  /** Edited `compute` source; absent means the plugin's own. */
  source?: string;
  intervals?: { mode: IntervalMode; base: string };
  pinScale?: PinScale;
  alerts?: IndicatorAlert[];
}

export function defaultsFor(plugin: IndicatorPlugin): Record<string, number> {
  return Object.fromEntries(plugin.params.map((p) => [p.key, p.default]));
}

/** The three controls a plotted line needs, with matching labels. */
export function lineStyleSpecs(series: string, label: string, color: string): StyleSpec[] {
  return [
    { target: "series", series, kind: "color", label: `${label} colour`, default: color },
    { target: "series", series, kind: "width", label: `${label} width`, default: 1 },
    { target: "series", series, kind: "lineStyle", label: `${label} style`, default: "solid" },
  ];
}

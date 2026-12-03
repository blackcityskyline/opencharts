import type { CandleData, IndicatorPoint } from "../indicators.ts";

/**
 * The indicator plugin contract.
 *
 * Upstream OpenCharts hard-codes eight indicators behind a switch in
 * `useIndicators`. This is the extension point instead: a plugin is data
 * (id, pane, defaults) plus one pure `compute`, and the renderer knows nothing
 * about any particular indicator. Adding one means writing a `compute` and
 * appending it to `INDICATOR_PLUGINS` — no union, no switch, no chart code.
 *
 * `compute` must be pure and cheap: it runs on every chart data change.
 */

export type IndicatorPane = "overlay" | "below";

export type LineStyleName = "solid" | "dotted" | "dashed";

/** One line or histogram the renderer creates on the chart. */
export interface SeriesSpec {
  /** Stable within a plugin; the renderer removes stale series by key. */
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
  defaultParams: Record<string, number>;
  compute(
    candles: CandleData[],
    params: Record<string, number>,
    ctx: IndicatorContext,
  ): IndicatorOutput;
}

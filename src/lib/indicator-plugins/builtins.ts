import {
  atr,
  bollingerBands,
  ema,
  macd,
  rsi,
  sma,
  stochastic,
  vwap,
} from "../indicators.ts";
import { lineStyleSpecs, type IndicatorPlugin, type SeriesSpec } from "./types.ts";

/**
 * The eight indicators upstream ships, ported to the plugin contract.
 * Visuals (colours, widths, scales, reference levels) match the old
 * `useIndicators` switch exactly.
 */

const SMA: IndicatorPlugin = {
  id: "SMA",
  label: "Simple Moving Average",
  pane: "overlay",
  color: "#f0b90b",
  params: [{ key: "period", label: "Period", kind: "number", default: 20, min: 1, max: 500, step: 1 }],
  style: lineStyleSpecs("sma", "Line", "#f0b90b"),
  compute: (candles, p) => ({
    series: [
      {
        key: "sma",
        kind: "line",
        points: sma(candles, p.period ?? 20),
        scale: "right",
        color: SMA.color,
        lineWidth: 1,
      },
    ],
  }),
};

const EMA: IndicatorPlugin = {
  id: "EMA",
  label: "Exponential Moving Average",
  pane: "overlay",
  color: "#e377c2",
  params: [{ key: "period", label: "Period", kind: "number", default: 20, min: 1, max: 500, step: 1 }],
  style: lineStyleSpecs("ema", "Line", "#e377c2"),
  compute: (candles, p) => ({
    series: [
      {
        key: "ema",
        kind: "line",
        points: ema(candles, p.period ?? 20),
        scale: "right",
        color: EMA.color,
        lineWidth: 1,
      },
    ],
  }),
};

const RSI: IndicatorPlugin = {
  id: "RSI",
  label: "Relative Strength Index",
  pane: "below",
  color: "#8884d8",
  params: [{ key: "period", label: "Period", kind: "number", default: 14, min: 2, max: 500, step: 1 }],
  style: [
    ...lineStyleSpecs("rsi", "RSI line", "#8884d8"),
    { target: "levels", kind: "color", label: "Levels colour", default: "#555555" },
    { target: "levels", kind: "lineStyle", label: "Levels style", default: "dashed" },
  ],
  compute: (candles, p) => ({
    series: [
      {
        key: "rsi",
        kind: "line",
        points: rsi(candles, p.period ?? 14),
        scale: "rsi",
        color: RSI.color,
        lineWidth: 1,
        levels: [
          { price: 70, color: "#555", lineStyle: "dashed" },
          { price: 30, color: "#555", lineStyle: "dashed" },
        ],
      },
    ],
  }),
};

const MACD: IndicatorPlugin = {
  id: "MACD",
  label: "MACD",
  pane: "below",
  color: "#2196f3",
  params: [
    { key: "fast", label: "Fast", kind: "number", default: 12, min: 1, max: 200, step: 1 },
    { key: "slow", label: "Slow", kind: "number", default: 26, min: 2, max: 400, step: 1 },
    { key: "signal", label: "Signal", kind: "number", default: 9, min: 1, max: 200, step: 1 },
  ],
  style: [
    ...lineStyleSpecs("macd", "MACD", "#2196f3"),
    ...lineStyleSpecs("signal", "Signal line", "#ff9800"),
    { target: "series", series: "histogram", kind: "color", label: "Histogram colour", default: "#26a69a" },
  ],
  compute: (candles, p, ctx) => {
    const data = macd(candles, p.fast ?? 12, p.slow ?? 26, p.signal ?? 9);
    return {
      series: [
        {
          key: "macd",
          kind: "line",
          points: data.macd,
          scale: "macd",
          color: "#2196f3",
          lineWidth: 1,
        },
        {
          key: "signal",
          kind: "line",
          points: data.signal,
          scale: "macd",
          color: "#ff9800",
          lineWidth: 1,
        },
        {
          key: "histogram",
          kind: "histogram",
          points: data.histogram,
          scale: "macd",
          colorFor: (v) => (v >= 0 ? ctx.colors.up : ctx.colors.down) + "99",
        },
      ],
    };
  },
};

const BOLL: IndicatorPlugin = {
  id: "BOLL",
  label: "Bollinger Bands",
  pane: "overlay",
  color: "#26a69a",
  params: [
    { key: "period", label: "Period", kind: "number", default: 20, min: 2, max: 500, step: 1 },
    { key: "stdDev", label: "Std dev", kind: "number", default: 2, min: 0.1, max: 10, step: 0.1 },
  ],
  style: [
    ...lineStyleSpecs("upper", "Upper band", "#26a69a80"),
    ...lineStyleSpecs("middle", "Middle band", "#26a69a"),
    ...lineStyleSpecs("lower", "Lower band", "#26a69a80"),
  ],
  compute: (candles, p) => {
    const data = bollingerBands(candles, p.period ?? 20, p.stdDev ?? 2);
    const faint = BOLL.color + "80";
    return {
      series: [
        {
          key: "upper",
          kind: "line",
          points: data.upper,
          scale: "right",
          color: faint,
          lineWidth: 1,
        },
        {
          key: "middle",
          kind: "line",
          points: data.middle,
          scale: "right",
          color: BOLL.color,
          lineWidth: 1,
        },
        {
          key: "lower",
          kind: "line",
          points: data.lower,
          scale: "right",
          color: faint,
          lineWidth: 1,
        },
      ],
    };
  },
};

const ATR: IndicatorPlugin = {
  id: "ATR",
  label: "Average True Range",
  pane: "below",
  color: "#ff7043",
  params: [{ key: "period", label: "Period", kind: "number", default: 14, min: 1, max: 500, step: 1 }],
  style: lineStyleSpecs("atr", "Line", "#ff7043"),
  compute: (candles, p) => ({
    series: [
      {
        key: "atr",
        kind: "line",
        points: atr(candles, p.period ?? 14),
        scale: "atr",
        color: ATR.color,
        lineWidth: 1,
      },
    ],
  }),
};

const STOCH: IndicatorPlugin = {
  id: "STOCH",
  label: "Stochastic Oscillator",
  pane: "below",
  color: "#ab47bc",
  params: [
    { key: "kPeriod", label: "%K length", kind: "number", default: 14, min: 1, max: 200, step: 1 },
    { key: "dPeriod", label: "%D smoothing", kind: "number", default: 3, min: 1, max: 100, step: 1 },
  ],
  style: [
    ...lineStyleSpecs("k", "%K line", "#ab47bc"),
    ...lineStyleSpecs("d", "%D line", "#ff7043"),
  ],
  compute: (candles, p) => {
    const data = stochastic(candles, p.kPeriod ?? 14, p.dPeriod ?? 3);
    return {
      series: [
        {
          key: "k",
          kind: "line",
          points: data.k,
          scale: "stoch",
          color: "#ab47bc",
          lineWidth: 1,
        },
        {
          key: "d",
          kind: "line",
          points: data.d,
          scale: "stoch",
          color: "#ff7043",
          lineWidth: 1,
        },
      ],
    };
  },
};

const VWAP: IndicatorPlugin = {
  id: "VWAP",
  label: "Volume Weighted Avg Price",
  pane: "overlay",
  color: "#42a5f5",
  params: [],
  style: lineStyleSpecs("vwap", "Line", "#42a5f5"),
  compute: (candles) => ({
    series: [
      {
        key: "vwap",
        kind: "line",
        points: vwap(candles),
        scale: "right",
        color: VWAP.color,
        lineWidth: 2,
        lineStyle: "dashed",
      },
    ],
  }),
};

/**
 * Volume as a pane indicator: coloured by candle direction, with an optional
 * moving average. It used to be a permanent series under the candles.
 */
const VOLUME: IndicatorPlugin = {
  id: "VOL",
  label: "Volume",
  pane: "below",
  color: "#26a69a",
  params: [
    { key: "ma", label: "MA period (0 = off)", kind: "number", default: 0, min: 0, max: 200, step: 1 },
  ],
  style: [
    { target: "series", series: "up", kind: "color", label: "Up bar colour", default: "#26a69a" },
    { target: "series", series: "down", kind: "color", label: "Down bar colour", default: "#ef5350" },
    ...lineStyleSpecs("ma", "MA line", "#f0b90b"),
  ],
  compute: (candles, p, ctx) => {
    const sided = (up: boolean) =>
      candles
        .filter((c) => (c.volume ?? 0) > 0 && c.close >= c.open === up)
        .map((c) => ({ time: c.time, value: c.volume ?? 0 }));
    const series: SeriesSpec[] = [
      {
        key: "up",
        kind: "histogram",
        points: sided(true),
        scale: "volume",
        color: ctx.colors.up + "99",
      },
      {
        key: "down",
        kind: "histogram",
        points: sided(false),
        scale: "volume",
        color: ctx.colors.down + "99",
      },
    ];
    const period = p.ma ?? 0;
    if (period > 0) {
      const volumes = candles.filter((c) => (c.volume ?? 0) > 0);
      const average: Array<{ time: number; value: number }> = [];
      let sum = 0;
      for (let i = 0; i < volumes.length; i++) {
        sum += volumes[i]!.volume ?? 0;
        if (i >= period) sum -= volumes[i - period]!.volume ?? 0;
        if (i >= period - 1) average.push({ time: volumes[i]!.time, value: sum / period });
      }
      series.push({
        key: "ma",
        kind: "line",
        points: average,
        scale: "volume",
        color: "#f0b90b",
        lineWidth: 1,
      });
    }
    return { series };
  },
};

export const BUILTIN_INDICATORS = [
  SMA,
  EMA,
  RSI,
  MACD,
  BOLL,
  ATR,
  STOCH,
  VWAP,
  VOLUME,
] as const satisfies readonly IndicatorPlugin[];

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
import type { IndicatorPlugin } from "./types.ts";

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
  defaultParams: { period: 20 },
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
  defaultParams: { period: 20 },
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
  defaultParams: { period: 14 },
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
  defaultParams: { fast: 12, slow: 26, signal: 9 },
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
  defaultParams: { period: 20, stdDev: 2 },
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
  defaultParams: { period: 14 },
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
  defaultParams: { kPeriod: 14, dPeriod: 3 },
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
  defaultParams: {},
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

export const BUILTIN_INDICATORS = [
  SMA,
  EMA,
  RSI,
  MACD,
  BOLL,
  ATR,
  STOCH,
  VWAP,
] as const satisfies readonly IndicatorPlugin[];

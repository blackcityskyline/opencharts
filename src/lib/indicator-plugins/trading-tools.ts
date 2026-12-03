import type { CandleData, IndicatorPoint } from "../indicators.ts";
import { atr, ema, sma } from "../indicators.ts";
import type { IndicatorPlugin, MarkerSpec } from "./types.ts";

/**
 * Ports of the "Trading Tools [bobbyfischer]" Pine v6 indicator.
 *
 * The Pine source is one 1500-line overlay; here each module is its own plugin
 * so it can be toggled, tested and reasoned about separately. Numeric defaults
 * match the Pine inputs.
 */

// ── EMA set (tt.pine § EMA) ─────────────────────────────────
//
// Source is ohlc4, not close, and the Pine defaults show only the first line.
// The colours keep the original alpha so the stacked EMAs read as one band.

/** Pine's `ohlc4`. */
function ohlc4(candles: CandleData[]): number[] {
  return candles.map((c) => (c.open + c.high + c.low + c.close) / 4);
}

function emaOf(values: number[], period: number, times: number[]): IndicatorPoint[] {
  const out: IndicatorPoint[] = [];
  if (period < 1 || values.length < period) return out;
  const k = 2 / (period + 1);
  let seed = 0;
  for (let i = 0; i < period; i++) seed += values[i]!;
  let prev = seed / period;
  out.push({ time: times[period - 1]!, value: prev });
  for (let i = period; i < values.length; i++) {
    prev = values[i]! * k + prev * (1 - k);
    out.push({ time: times[i]!, value: prev });
  }
  return out;
}

const TT_EMA: IndicatorPlugin = {
  id: "TT_EMA",
  label: "TT: EMA set (ohlc4)",
  pane: "overlay",
  color: "#2195f3",
  defaultParams: { length1: 20, length2: 50, length3: 200, show1: 1, show2: 0, show3: 0 },
  compute: (candles, p) => {
    const src = ohlc4(candles);
    const times = candles.map((c) => c.time);
    const lines = [
      { key: "ema1", length: p.length1 ?? 20, show: p.show1 ?? 1, color: "#48464664", width: 1 },
      { key: "ema2", length: p.length2 ?? 50, show: p.show2 ?? 0, color: "#2195f323", width: 1 },
      { key: "ema3", length: p.length3 ?? 200, show: p.show3 ?? 0, color: "#48ac4b1a", width: 1 },
    ];
    return {
      series: lines
        .filter((l) => l.show)
        .map((l) => ({
          key: l.key,
          kind: "line" as const,
          points: emaOf(src, l.length, times),
          scale: "right",
          color: l.color,
          lineWidth: l.width,
        })),
    };
  },
};

// ── Keltner Channels (tt.pine § Keltner Channels) ───────────
//
// Pine offers three band ranges: ATR (Wilder), TR (raw true range, no
// smoothing) and Range (RMA of high-low). Our `atr()` covers the first.

function trueRange(candles: CandleData[], smoothWith?: number): IndicatorPoint[] {
  const out: IndicatorPoint[] = [];
  for (let i = 1; i < candles.length; i++) {
    const c = candles[i]!;
    const prev = candles[i - 1]!;
    out.push({
      time: c.time,
      value: Math.max(c.high - c.low, Math.abs(c.high - prev.close), Math.abs(c.low - prev.close)),
    });
  }
  if (smoothWith == null || smoothWith < 1) return out;

  // Wilder's RMA, seeded with the simple mean, as Pine's ta.rma.
  const period = smoothWith;
  if (out.length < period) return [];
  const smoothed: IndicatorPoint[] = [];
  let sum = 0;
  for (let i = 0; i < period; i++) sum += out[i]!.value;
  let prev = sum / period;
  smoothed.push({ time: out[period - 1]!.time, value: prev });
  for (let i = period; i < out.length; i++) {
    prev = (prev * (period - 1) + out[i]!.value) / period;
    smoothed.push({ time: out[i]!.time, value: prev });
  }
  return smoothed;
}

const TT_KC: IndicatorPlugin = {
  id: "TT_KC",
  label: "TT: Keltner Channels",
  pane: "overlay",
  color: "#2962ff",
  // maType: 0 EMA, 1 SMA. bandStyle: 0 ATR, 1 TR, 2 Range.
  defaultParams: { length: 20, mult: 2, atrLength: 20, maType: 0, bandStyle: 0 },
  compute: (candles, p) => {
    const length = p.length ?? 20;
    const mult = p.mult ?? 2;
    const basis = (p.maType ?? 0) === 0 ? ema(candles, length) : sma(candles, length);
    const range = (p.bandStyle ?? 0) === 0 ? atr(candles, p.atrLength ?? 20) : trueRange(candles, length);
    const rangeByTime = new Map(range.map((r) => [r.time, r.value]));
    const upper: IndicatorPoint[] = [];
    const middle: IndicatorPoint[] = [];
    const lower: IndicatorPoint[] = [];
    for (const b of basis) {
      const r = rangeByTime.get(b.time);
      if (r === undefined) continue;
      middle.push(b);
      upper.push({ time: b.time, value: b.value + r * mult });
      lower.push({ time: b.time, value: b.value - r * mult });
    }
    return {
      series: [
        { key: "upper", kind: "line", points: upper, scale: "right", color: TT_KC.color, lineWidth: 1 },
        { key: "basis", kind: "line", points: middle, scale: "right", color: TT_KC.color, lineWidth: 1 },
        { key: "lower", kind: "line", points: lower, scale: "right", color: TT_KC.color, lineWidth: 1 },
      ],
    };
  },
};

// ── Fractals with ST → IT → LT promotion (tt.pine § Fractals) ──
//
// A pivot is a bar whose high (or low) is strictly beyond `dp` neighbours on
// both sides. Every pivot enters short-term; whenever the middle of the last
// three entries is itself a local extreme, it is promoted: ST → IT → LT. The
// more promotions a pivot survives, the stronger the structure it marks.

interface Pivot {
  time: number;
  price: number;
  isHigh: boolean;
}

export interface FractalLevels {
  shortTerm: Pivot[];
  intermediate: Pivot[];
  longTerm: Pivot[];
}

/** Middle of the last three entries is a local extreme vs its two neighbours. */
function promoted(entries: Pivot[]): Pivot | null {
  if (entries.length < 3) return null;
  const last = entries[entries.length - 1]!;
  const mid = entries[entries.length - 2]!;
  const third = entries[entries.length - 3]!;
  const extreme = mid.isHigh
    ? last.price < mid.price && mid.price > third.price
    : last.price > mid.price && mid.price < third.price;
  return extreme ? mid : null;
}

/**
 * Detection plus promotion, in one pass over the bars.
 * `bars` is the Pine "3 or 5 Bar Fractal" toggle.
 *
 * Highs and lows are tracked separately, as in the Pine source (six arrays):
 * a swing in the low ladder must never be compared against a high.
 */
export function detectFractals(
  candles: CandleData[],
  periods = 2,
  bars: 3 | 5 = 3,
): FractalLevels {
  const dp = Math.max(2, Math.floor(periods));
  const span = bars === 5 ? dp : dp - 1;
  const result: FractalLevels = { shortTerm: [], intermediate: [], longTerm: [] };

  const stHigh: Pivot[] = [];
  const stLow: Pivot[] = [];
  const itHigh: Pivot[] = [];
  const itLow: Pivot[] = [];
  const ltHigh: Pivot[] = [];
  const ltLow: Pivot[] = [];

  const push = (st: Pivot[], it: Pivot[], lt: Pivot[], pivot: Pivot) => {
    st.push(pivot);
    result.shortTerm.push(pivot);

    const up = promoted(st);
    if (!up) return;
    // Pine skips a promotion that repeats the previous price.
    if (it.length === 0 || it[it.length - 1]!.price !== up.price) {
      it.push(up);
      result.intermediate.push(up);
    }

    const up2 = promoted(it);
    if (!up2) return;
    if (lt.length === 0 || lt[lt.length - 1]!.price !== up2.price) {
      lt.push(up2);
      result.longTerm.push(up2);
    }
  };

  for (let i = span; i + span < candles.length; i++) {
    const c = candles[i]!;
    let isHigh = true;
    let isLow = true;
    for (let k = 1; k <= span; k++) {
      if (candles[i - k]!.high >= c.high) isHigh = false;
      if (candles[i + k]!.high >= c.high) isHigh = false;
      if (candles[i - k]!.low <= c.low) isLow = false;
      if (candles[i + k]!.low <= c.low) isLow = false;
      if (!isHigh && !isLow) break;
    }
    if (isHigh) push(stHigh, itHigh, ltHigh, { time: c.time, price: c.high, isHigh: true });
    if (isLow) push(stLow, itLow, ltLow, { time: c.time, price: c.low, isHigh: false });
  }
  return result;
}

const TT_FRACTALS: IndicatorPlugin = {
  id: "TT_FRACTALS",
  label: "TT: Fractals (ST/IT/LT)",
  pane: "overlay",
  color: "#ffa500",
  // showShortTerm defaults off in Pine: short-term fires on almost every swing.
  defaultParams: { periods: 2, bars: 3, showShortTerm: 0, showIntermediate: 1, showLongTerm: 1 },
  compute: (candles, p) => {
    const { shortTerm, intermediate, longTerm } = detectFractals(
      candles,
      p.periods ?? 2,
      (p.bars ?? 3) === 5 ? 5 : 3,
    );
    const markers: MarkerSpec[] = [];
    const add = (pivots: Pivot[], color: string, size: number) => {
      for (const pivot of pivots) {
        markers.push({
          time: pivot.time,
          position: pivot.isHigh ? "aboveBar" : "belowBar",
          shape: pivot.isHigh ? "arrowDown" : "arrowUp",
          color,
          size,
        });
      }
    };
    if (p.showShortTerm) add(shortTerm, "#000000", 1);
    if (p.showIntermediate) add(intermediate, "#ffa500", 1.2);
    if (p.showLongTerm) add(longTerm, "#008000", 1.5);
    markers.sort((a, b) => a.time - b.time);
    return { markers };
  },
};

export const TRADING_TOOLS_INDICATORS = [
  TT_EMA,
  TT_KC,
  TT_FRACTALS,
] as const satisfies readonly IndicatorPlugin[];

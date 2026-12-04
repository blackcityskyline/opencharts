import type { CandleData, IndicatorPoint } from "../indicators.ts";
import { atr, ema, rsi, sma } from "../indicators.ts";
import { lineStyleSpecs, type IndicatorPlugin, type MarkerSpec, type SeriesSpec } from "./types.ts";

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
  params: [
    { key: "length1", label: "EMA 1", kind: "number", default: 20, min: 1, max: 1000, step: 1 },
    { key: "length2", label: "EMA 2", kind: "number", default: 50, min: 1, max: 1000, step: 1 },
    { key: "length3", label: "EMA 3", kind: "number", default: 200, min: 1, max: 1000, step: 1 },
    { key: "show1", label: "Show EMA 1", kind: "boolean", default: 1 },
    { key: "show2", label: "Show EMA 2", kind: "boolean", default: 0 },
    { key: "show3", label: "Show EMA 3", kind: "boolean", default: 0 },
  ],
  style: [
    ...lineStyleSpecs("ema1", "EMA 1", "#48464664"),
    ...lineStyleSpecs("ema2", "EMA 2", "#2195f323"),
    ...lineStyleSpecs("ema3", "EMA 3", "#48ac4b1a"),
  ],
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
// smoothing) and Range (RMA of high-low). Our `atr()` covers the first; the
// other two are built here.

/** Wilder's RMA, seeded with the simple mean, as Pine's `ta.rma`. */
function rmaPoints(values: number[], period: number, times: number[]): IndicatorPoint[] {
  if (period < 1 || values.length < period) return [];
  const out: IndicatorPoint[] = [];
  let sum = 0;
  for (let i = 0; i < period; i++) sum += values[i]!;
  let prev = sum / period;
  out.push({ time: times[period - 1]!, value: prev });
  for (let i = period; i < values.length; i++) {
    prev = (prev * (period - 1) + values[i]!) / period;
    out.push({ time: times[i]!, value: prev });
  }
  return out;
}

/** Pine's `ta.tr(true)`: max distance from the previous close, no smoothing. */
function trueRange(candles: CandleData[]): IndicatorPoint[] {
  const out: IndicatorPoint[] = [];
  for (let i = 1; i < candles.length; i++) {
    const c = candles[i]!;
    const prev = candles[i - 1]!;
    out.push({
      time: c.time,
      value: Math.max(c.high - c.low, Math.abs(c.high - prev.close), Math.abs(c.low - prev.close)),
    });
  }
  return out;
}

const TT_KC: IndicatorPlugin = {
  id: "TT_KC",
  label: "TT: Keltner Channels",
  pane: "overlay",
  color: "#2962ff",
  params: [
    { key: "length", label: "Length", kind: "number", default: 20, min: 1, max: 500, step: 1 },
    { key: "mult", label: "Multiplier", kind: "number", default: 2, min: 0.1, max: 20, step: 0.1 },
    { key: "atrLength", label: "ATR length", kind: "number", default: 20, min: 1, max: 500, step: 1 },
    {
      key: "maType",
      label: "MA type",
      kind: "select",
      default: 0,
      options: [
        { value: 0, label: "EMA" },
        { value: 1, label: "SMA" },
      ],
    },
    {
      key: "bandStyle",
      label: "Band range",
      kind: "select",
      default: 0,
      options: [
        { value: 0, label: "ATR" },
        { value: 1, label: "TR" },
        { value: 2, label: "Range" },
      ],
    },
  ],
  style: [
    ...lineStyleSpecs("upper", "Upper band", "#2962ff"),
    ...lineStyleSpecs("basis", "Basis", "#2962ff"),
    ...lineStyleSpecs("lower", "Lower band", "#2962ff"),
  ],
  compute: (candles, p) => {
    const length = p.length ?? 20;
    const mult = p.mult ?? 2;
    const basis = (p.maType ?? 0) === 0 ? ema(candles, length) : sma(candles, length);
    // Pine: ATR = ta.atr (Wilder), TR = ta.tr(true) unsmoothed, Range = ta.rma(high-low).
    const bandStyle = p.bandStyle ?? 0;
    const times = candles.map((c) => c.time);
    const range =
      bandStyle === 0
        ? atr(candles, p.atrLength ?? 20)
        : bandStyle === 1
          ? trueRange(candles)
          : rmaPoints(candles.map((c) => c.high - c.low), length, times);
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
  params: [
    { key: "periods", label: "Periods", kind: "number", default: 2, min: 2, max: 20, step: 1 },
    {
      key: "bars",
      label: "Fractal bars",
      kind: "select",
      default: 3,
      options: [
        { value: 3, label: "3" },
        { value: 5, label: "5" },
      ],
    },
    // Short-term defaults off in Pine: it fires on almost every swing.
    { key: "showShortTerm", label: "Short term", kind: "boolean", default: 0 },
    { key: "showIntermediate", label: "Intermediate term", kind: "boolean", default: 1 },
    { key: "showLongTerm", label: "Long term", kind: "boolean", default: 1 },
  ],
  style: [
    { target: "markers", kind: "color", label: "Marker colour", default: "#ffa500" },
  ],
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

/** Simple moving average over a raw series, keeping the original times. */
function smaOf(values: number[], period: number, times: number[]): IndicatorPoint[] {
  const out: IndicatorPoint[] = [];
  if (period < 1 || values.length < period) return out;
  let sum = 0;
  for (let i = 0; i < period; i++) sum += values[i]!;
  out.push({ time: times[period - 1]!, value: sum / period });
  for (let i = period; i < values.length; i++) {
    sum += values[i]! - values[i - period]!;
    out.push({ time: times[i]!, value: sum / period });
  }
  return out;
}

// ── 3/10 oscillator (tt2.pine § 3/10 Settings) ──────────────
//
// Linda Raschke's 3/10: the spread of two SMAs, its 16-bar signal, and the
// histogram of the two. All three share one pane and a zero line.

const TT_310: IndicatorPlugin = {
  id: "TT_310",
  label: "TT: 3/10 Oscillator",
  pane: "below",
  color: "#2e7d32",
  params: [
    { key: "fast", label: "Fast", kind: "number", default: 3, min: 1, max: 100, step: 1 },
    { key: "slow", label: "Slow", kind: "number", default: 10, min: 1, max: 200, step: 1 },
    { key: "signal", label: "Signal", kind: "number", default: 16, min: 1, max: 200, step: 1 },
  ],
  style: [
    { target: "series", series: "histogram", kind: "color", label: "Histogram colour", default: "#2e7d32" },
    ...lineStyleSpecs("line", "Line", "#008000"),
    ...lineStyleSpecs("signal", "Signal", "#c62828"),
    { target: "levels", kind: "color", label: "Zero line colour", default: "#888888" },
  ],
  compute: (candles, p) => {
    const fast = sma(candles, p.fast ?? 3);
    const slow = sma(candles, p.slow ?? 10);
    const slowByTime = new Map(slow.map((s) => [s.time, s.value]));
    const line: IndicatorPoint[] = [];
    for (const f of fast) {
      const s = slowByTime.get(f.time);
      if (s !== undefined) line.push({ time: f.time, value: f.value - s });
    }

    const signal = smaOf(
      line.map((l) => l.value),
      p.signal ?? 16,
      line.map((l) => l.time),
    );

    return {
      series: [
        {
          key: "histogram",
          kind: "histogram",
          points: line,
          scale: "tt310",
          colorFor: (v) => (v >= 0 ? "#2e7d3280" : "#c6282880"),
        },
        { key: "line", kind: "line", points: line, scale: "tt310", color: "#008000", lineWidth: 1 },
        { key: "signal", kind: "line", points: signal, scale: "tt310", color: "#c62828", lineWidth: 2 },
      ],
      levels: [{ price: 0, color: "#888", lineStyle: "solid" }],
    };
  },
};

// ── RSI with divergence (tt2.pine / rsi2) ───────────────────
//
// RSI 30/70 plus the classic pivot-based divergence markers. A pivot is
// confirmed only `lookback` bars after the fact, which is why every marker is
// placed on the pivot bar, not on the bar where it was detected.

interface RsiPivot {
  index: number;
  rsi: number;
  price: number;
  at: number; // confirmation bar index
}

function rsiPivots(
  rsiAt: (number | null)[],
  candles: CandleData[],
  lookback: number,
  kind: "low" | "high",
): RsiPivot[] {
  const out: RsiPivot[] = [];
  for (let i = lookback; i + lookback < rsiAt.length; i++) {
    const v = rsiAt[i];
    if (v == null) continue;
    let extreme = true;
    for (let k = 1; k <= lookback; k++) {
      const l = rsiAt[i - k];
      const r = rsiAt[i + k];
      if (l == null || r == null) {
        extreme = false;
        break;
      }
      if (kind === "low" ? l <= v || r <= v : l >= v || r >= v) {
        extreme = false;
        break;
      }
    }
    if (!extreme) continue;
    out.push({
      index: i,
      rsi: v,
      price: kind === "low" ? candles[i]!.low : candles[i]!.high,
      at: i + lookback,
    });
  }
  return out;
}

const TT_RSI_DIV: IndicatorPlugin = {
  id: "TT_RSI_DIV",
  label: "TT: RSI + divergence",
  pane: "below",
  color: "#7e57c2",
  // Divergence lookback/tolerance stay at the Pine defaults (5/5, 5..60 bars).
  params: [
    { key: "period", label: "RSI length", kind: "number", default: 14, min: 2, max: 200, step: 1 },
    {
      key: "maType",
      label: "Smoothing",
      kind: "select",
      default: 1,
      options: [
        { value: 0, label: "None" },
        { value: 1, label: "SMA" },
        { value: 2, label: "EMA" },
      ],
    },
    { key: "maLength", label: "Smoothing length", kind: "number", default: 14, min: 2, max: 200, step: 1 },
    { key: "showRegular", label: "Regular divergence", kind: "boolean", default: 1 },
    { key: "showHidden", label: "Hidden divergence", kind: "boolean", default: 0 },
  ],
  style: [
    ...lineStyleSpecs("rsi", "RSI line", "#7e57c2"),
    ...lineStyleSpecs("smoothing", "Smoothing", "#ffb74d"),
    { target: "levels", kind: "color", label: "Levels colour", default: "#787b86" },
    { target: "markers", kind: "color", label: "Divergence colour", default: "#ffa500" },
  ],
  compute: (candles, p) => {
    const period = p.period ?? 14;
    const points = rsi(candles, period);
    const at = new Map(points.map((pt) => [pt.time, pt.value]));
    const rsiAt: (number | null)[] = candles.map((c) => at.get(c.time) ?? null);

    const series: SeriesSpec[] = [
      {
        key: "rsi",
        kind: "line" as const,
        points,
        scale: "ttrsi",
        color: "#7e57c2",
        lineWidth: 1,
        levels: [
          { price: 70, color: "#787b86", lineStyle: "dashed" as const },
          { price: 50, color: "#787b8650", lineStyle: "dashed" as const },
          { price: 30, color: "#787b86", lineStyle: "dashed" as const },
        ],
      },
    ];

    const maType = p.maType ?? 1;
    if (maType !== 0) {
      const present = points;
      const smooth = maType === 2
        ? emaOf(present.map((m) => m.value), p.maLength ?? 14, present.map((m) => m.time))
        : smaOf(present.map((m) => m.value), p.maLength ?? 14, present.map((m) => m.time));
      series.push({
        key: "smoothing",
        kind: "line" as const,
        points: smooth,
        scale: "ttrsi",
        color: "#d4c200",
        lineWidth: 1,
      });
    }

    const markers: MarkerSpec[] = [];
    if (p.showRegular || p.showHidden) {
      const lb = 5;
      const lows = rsiPivots(rsiAt, candles, lb, "low");
      const highs = rsiPivots(rsiAt, candles, lb, "high");
      const inRange = (a: RsiPivot, b: RsiPivot) => {
        const bars = a.at - b.at;
        return bars >= 5 && bars <= 60;
      };
      const mark = (pivot: RsiPivot, position: MarkerSpec["position"], color: string, text: string) =>
        markers.push({ time: candles[pivot.index]!.time, position, shape: position === "belowBar" ? "arrowUp" : "arrowDown", color, text });

      for (let i = 1; i < lows.length; i++) {
        const cur = lows[i]!;
        const prev = lows[i - 1]!;
        if (!inRange(cur, prev)) continue;
        const priceLL = cur.price < prev.price;
        const priceHL = cur.price > prev.price;
        const oscHL = cur.rsi > prev.rsi;
        const oscLL = cur.rsi < prev.rsi;
        if (p.showRegular && priceLL && oscHL) mark(cur, "belowBar", "#4caf50", "Bull");
        if (p.showHidden && priceHL && oscLL) mark(cur, "belowBar", "#4caf5080", "H Bull");
      }
      for (let i = 1; i < highs.length; i++) {
        const cur = highs[i]!;
        const prev = highs[i - 1]!;
        if (!inRange(cur, prev)) continue;
        const priceHH = cur.price > prev.price;
        const priceLH = cur.price < prev.price;
        const oscLH = cur.rsi < prev.rsi;
        const oscHH = cur.rsi > prev.rsi;
        if (p.showRegular && priceHH && oscLH) mark(cur, "aboveBar", "#f44336", "Bear");
        if (p.showHidden && priceLH && oscHH) mark(cur, "aboveBar", "#f4433680", "H Bear");
      }
      markers.sort((a, b) => a.time - b.time);
    }

    return { series, markers };
  },
};

export const TRADING_TOOLS_INDICATORS = [
  TT_EMA,
  TT_KC,
  TT_FRACTALS,
  TT_310,
  TT_RSI_DIV,
] as const satisfies readonly IndicatorPlugin[];

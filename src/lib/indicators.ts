/**
 * Technical Indicator Calculations
 * Pure functions for computing chart indicators from OHLCV candle data.
 */

export interface CandleData {
  time: number;
  open: number;
  high: number;
  low: number;
  close: number;
  volume?: number;
}

export interface IndicatorPoint {
  time: number;
  value: number;
  /** Optional per-point colour, preserved from an SDK script's `c.plot`. */
  color?: string;
}

/**
 * Coerce a period to a usable positive integer, or null when it is unusable.
 *
 * Without this a zero, negative, fractional or missing period indexed off the
 * front of the candle array (`candles[-1]!.close`) and threw inside render,
 * which the ErrorBoundary turns into a blank terminal. Registry entries are
 * fixed today, but adding an indicator is a documented extension point.
 */
function validPeriod(period: number | undefined | null, min = 1): number | null {
  if (period == null || !Number.isFinite(period)) return null;
  const floored = Math.floor(period);
  return floored >= min ? floored : null;
}

// ── Simple Moving Average ────────────────────────────────────
export function sma(candles: CandleData[], period: number): IndicatorPoint[] {
  const result: IndicatorPoint[] = [];
  const p = validPeriod(period);
  if (p === null || candles.length < p) return result;
  period = p;

  let sum = 0;
  for (let i = 0; i < period; i++) sum += candles[i]!.close;

  result.push({ time: candles[period - 1]!.time, value: sum / period });

  for (let i = period; i < candles.length; i++) {
    sum += candles[i]!.close - candles[i - period]!.close;
    result.push({ time: candles[i]!.time, value: sum / period });
  }
  return result;
}

// ── Exponential Moving Average ───────────────────────────────
export function ema(candles: CandleData[], period: number): IndicatorPoint[] {
  const result: IndicatorPoint[] = [];
  const p = validPeriod(period);
  if (p === null || candles.length < p) return result;
  period = p;

  const k = 2 / (period + 1);

  // Seed with SMA
  let sum = 0;
  for (let i = 0; i < period; i++) sum += candles[i]!.close;
  let prev = sum / period;
  result.push({ time: candles[period - 1]!.time, value: prev });

  for (let i = period; i < candles.length; i++) {
    prev = candles[i]!.close * k + prev * (1 - k);
    result.push({ time: candles[i]!.time, value: prev });
  }
  return result;
}

/**
 * Wilder's RSI from average gain/loss. A flat stretch has no gains *and* no
 * losses — that is neutral (50), not maximally overbought, which is what the
 * bare `avgLoss === 0 → 100` rule used to report.
 */
function rsiFrom(avgGain: number, avgLoss: number): number {
  if (avgLoss === 0) return avgGain === 0 ? 50 : 100;
  return 100 - 100 / (1 + avgGain / avgLoss);
}

// ── Relative Strength Index ──────────────────────────────────
export function rsi(candles: CandleData[], period = 14): IndicatorPoint[] {
  const result: IndicatorPoint[] = [];
  const p = validPeriod(period);
  if (p === null || candles.length < p + 1) return result;
  period = p;

  let avgGain = 0;
  let avgLoss = 0;

  // First period
  for (let i = 1; i <= period; i++) {
    const change = candles[i]!.close - candles[i - 1]!.close;
    if (change > 0) avgGain += change;
    else avgLoss += Math.abs(change);
  }
  avgGain /= period;
  avgLoss /= period;

  result.push({ time: candles[period]!.time, value: rsiFrom(avgGain, avgLoss) });

  for (let i = period + 1; i < candles.length; i++) {
    const change = candles[i]!.close - candles[i - 1]!.close;
    const gain = change > 0 ? change : 0;
    const loss = change < 0 ? Math.abs(change) : 0;
    avgGain = (avgGain * (period - 1) + gain) / period;
    avgLoss = (avgLoss * (period - 1) + loss) / period;
    result.push({ time: candles[i]!.time, value: rsiFrom(avgGain, avgLoss) });
  }
  return result;
}

// ── MACD ─────────────────────────────────────────────────────
export interface MACDResult {
  macd: IndicatorPoint[];
  signal: IndicatorPoint[];
  histogram: IndicatorPoint[];
}

export function macd(
  candles: CandleData[],
  fastPeriod = 12,
  slowPeriod = 26,
  signalPeriod = 9,
): MACDResult {
  const fast = validPeriod(fastPeriod);
  const slow = validPeriod(slowPeriod);
  const signalLen = validPeriod(signalPeriod);
  if (fast === null || slow === null || signalLen === null) {
    return { macd: [], signal: [], histogram: [] };
  }
  signalPeriod = signalLen;
  const fastEma = ema(candles, fast);
  const slowEma = ema(candles, slow);

  // Align by time
  const slowTimes = new Map(slowEma.map((p) => [p.time, p.value]));
  const macdLine: IndicatorPoint[] = [];
  for (const fp of fastEma) {
    const sv = slowTimes.get(fp.time);
    if (sv !== undefined) {
      macdLine.push({ time: fp.time, value: fp.value - sv });
    }
  }

  // Signal line = EMA of MACD line
  const signalLine: IndicatorPoint[] = [];
  if (macdLine.length >= signalPeriod) {
    const k = 2 / (signalPeriod + 1);
    let sum = 0;
    for (let i = 0; i < signalPeriod; i++) sum += macdLine[i]!.value;
    let prev = sum / signalPeriod;
    signalLine.push({ time: macdLine[signalPeriod - 1]!.time, value: prev });

    for (let i = signalPeriod; i < macdLine.length; i++) {
      prev = macdLine[i]!.value * k + prev * (1 - k);
      signalLine.push({ time: macdLine[i]!.time, value: prev });
    }
  }

  // Histogram = MACD - Signal
  const signalTimes = new Map(signalLine.map((p) => [p.time, p.value]));
  const histogram: IndicatorPoint[] = [];
  for (const mp of macdLine) {
    const sv = signalTimes.get(mp.time);
    if (sv !== undefined) {
      histogram.push({ time: mp.time, value: mp.value - sv });
    }
  }

  return { macd: macdLine, signal: signalLine, histogram };
}

// ── Bollinger Bands ──────────────────────────────────────────
export interface BollingerResult {
  upper: IndicatorPoint[];
  middle: IndicatorPoint[];
  lower: IndicatorPoint[];
}

export function bollingerBands(
  candles: CandleData[],
  period = 20,
  stdDevMultiplier = 2,
): BollingerResult {
  const upper: IndicatorPoint[] = [];
  const middle: IndicatorPoint[] = [];
  const lower: IndicatorPoint[] = [];

  const p = validPeriod(period);
  if (p === null || candles.length < p) return { upper, middle, lower };
  period = p;

  for (let i = period - 1; i < candles.length; i++) {
    let sum = 0;
    for (let j = i - period + 1; j <= i; j++) sum += candles[j]!.close;
    const avg = sum / period;

    let variance = 0;
    for (let j = i - period + 1; j <= i; j++) {
      variance += (candles[j]!.close - avg) ** 2;
    }
    const stdDev = Math.sqrt(variance / period);

    const t = candles[i]!.time;
    middle.push({ time: t, value: avg });
    upper.push({ time: t, value: avg + stdDevMultiplier * stdDev });
    lower.push({ time: t, value: avg - stdDevMultiplier * stdDev });
  }

  return { upper, middle, lower };
}

// ── Average True Range ───────────────────────────────────────
export function atr(candles: CandleData[], period = 14): IndicatorPoint[] {
  const result: IndicatorPoint[] = [];
  const p = validPeriod(period);
  if (p === null || candles.length < p + 1) return result;
  period = p;

  const trs: number[] = [];
  for (let i = 1; i < candles.length; i++) {
    const tr = Math.max(
      candles[i]!.high - candles[i]!.low,
      Math.abs(candles[i]!.high - candles[i - 1]!.close),
      Math.abs(candles[i]!.low - candles[i - 1]!.close),
    );
    trs.push(tr);
  }

  let sum = 0;
  for (let i = 0; i < period; i++) sum += trs[i]!;
  let prev = sum / period;
  result.push({ time: candles[period]!.time, value: prev });

  for (let i = period; i < trs.length; i++) {
    prev = (prev * (period - 1) + trs[i]!) / period;
    result.push({ time: candles[i + 1]!.time, value: prev });
  }
  return result;
}

// ── Stochastic Oscillator ────────────────────────────────────
export interface StochasticResult {
  k: IndicatorPoint[];
  d: IndicatorPoint[];
}

export function stochastic(candles: CandleData[], kPeriod = 14, dPeriod = 3): StochasticResult {
  const kLine: IndicatorPoint[] = [];
  const kLen = validPeriod(kPeriod);
  const dLen = validPeriod(dPeriod);
  if (kLen === null || dLen === null || candles.length < kLen) return { k: [], d: [] };
  kPeriod = kLen;
  dPeriod = dLen;

  for (let i = kPeriod - 1; i < candles.length; i++) {
    let highest = -Infinity;
    let lowest = Infinity;
    for (let j = i - kPeriod + 1; j <= i; j++) {
      if (candles[j]!.high > highest) highest = candles[j]!.high;
      if (candles[j]!.low < lowest) lowest = candles[j]!.low;
    }
    const range = highest - lowest;
    const kVal = range === 0 ? 50 : ((candles[i]!.close - lowest) / range) * 100;
    kLine.push({ time: candles[i]!.time, value: kVal });
  }

  // %D = SMA of %K
  const dLine: IndicatorPoint[] = [];
  if (kLine.length >= dPeriod) {
    let sum = 0;
    for (let i = 0; i < dPeriod; i++) sum += kLine[i]!.value;
    dLine.push({ time: kLine[dPeriod - 1]!.time, value: sum / dPeriod });
    for (let i = dPeriod; i < kLine.length; i++) {
      sum += kLine[i]!.value - kLine[i - dPeriod]!.value;
      dLine.push({ time: kLine[i]!.time, value: sum / dPeriod });
    }
  }

  return { k: kLine, d: dLine };
}

// ── Volume Weighted Average Price ────────────────────────────
export function vwap(candles: CandleData[]): IndicatorPoint[] {
  const result: IndicatorPoint[] = [];
  let cumVolPrice = 0;
  let cumVol = 0;

  for (const c of candles) {
    const typicalPrice = (c.high + c.low + c.close) / 3;
    const vol = Number.isFinite(c.volume) && (c.volume ?? 0) > 0 ? c.volume! : 0;
    cumVolPrice += typicalPrice * vol;
    cumVol += vol;
    // Before any volume has traded VWAP is just the typical price — dividing by
    // a zero denominator produced NaN and broke the whole series.
    result.push({ time: c.time, value: cumVol > 0 ? cumVolPrice / cumVol : typicalPrice });
  }
  return result;
}

// ── Fixed-range volume profile and anchored VWAP (61.16) ────

export interface VolumeProfileOptions {
  low: number;
  high: number;
  bins?: number;
  valueArea?: number;
  tickVolume?: boolean;
}

export interface VolumeProfileBin {
  low: number;
  high: number;
  volume: number;
  inValueArea: boolean;
}

export interface VolumeProfile {
  bins: VolumeProfileBin[];
  poc: number;
  pocBin: number;
  pocLow: number;
  pocHigh: number;
  vah: number;
  val: number;
  valueAreaHigh: number;
  valueAreaLow: number;
  totalVolume: number;
  tickVolume: boolean;
  volumeLabel: "tick volume" | "volume";
}

export function isTickVolumeSource(source?: string): boolean {
  const value = (source ?? "").toLowerCase();
  return value.includes("oanda") || value.includes("ctrader");
}

export function volumeLabel(tickVolume: boolean): "tick volume" | "volume" {
  return tickVolume ? "tick volume" : "volume";
}

export function fixedRangeVolumeProfile(
  candles: readonly CandleData[],
  options: VolumeProfileOptions,
): VolumeProfile {
  const low = Math.min(options.low, options.high);
  const high = Math.max(options.low, options.high);
  const count = Math.max(1, Math.floor(options.bins ?? 24));
  const span = high - low;
  const step = span > 0 ? span / count : 1;
  const volumes = new Array<number>(count).fill(0);
  const add = (index: number, volume: number) => {
    if (index >= 0 && index < count && Number.isFinite(volume)) volumes[index]! += volume;
  };
  const binAt = (price: number) =>
    Math.max(0, Math.min(count - 1, Math.floor((price - low) / step)));

  for (const candle of candles) {
    const volume = Number.isFinite(candle.volume) && (candle.volume ?? 0) > 0 ? candle.volume! : 0;
    if (volume <= 0) continue;
    const cLow = Math.min(candle.low, candle.high);
    const cHigh = Math.max(candle.low, candle.high);
    const overlapLow = Math.max(low, cLow);
    const overlapHigh = Math.min(high, cHigh);
    if (overlapHigh < overlapLow) continue;
    const candleSpan = cHigh - cLow;
    if (candleSpan <= 0 || span <= 0) {
      add(binAt(cLow), volume);
      continue;
    }
    const first = binAt(overlapLow);
    const last = binAt(overlapHigh - Math.max(Number.EPSILON, step * 1e-9));
    for (let index = first; index <= last; index++) {
      const bLow = low + index * step;
      const bHigh = bLow + step;
      const covered = Math.max(0, Math.min(overlapHigh, bHigh) - Math.max(overlapLow, bLow));
      if (covered > 0) add(index, (volume * covered) / candleSpan);
    }
  }

  let pocBin = 0;
  for (let index = 1; index < count; index++) {
    if (volumes[index]! > volumes[pocBin]!) pocBin = index;
  }
  const totalVolume = volumes.reduce((sum, value) => sum + value, 0);
  const share = Math.min(1, Math.max(0, options.valueArea ?? 0.7));
  const target = totalVolume * share;
  const included = new Set<number>([pocBin]);
  let area = volumes[pocBin]!;
  let left = pocBin - 1;
  let right = pocBin + 1;
  while (area < target - 1e-9 && (left >= 0 || right < count)) {
    const leftVolume = left >= 0 ? volumes[left]! : -1;
    const rightVolume = right < count ? volumes[right]! : -1;
    if (leftVolume < 0 && rightVolume < 0) break;
    if (rightVolume > leftVolume) {
      included.add(right);
      area += rightVolume;
      right += 1;
    } else {
      included.add(left);
      area += leftVolume;
      left -= 1;
    }
  }
  const firstIncluded = Math.min(...included);
  const lastIncluded = Math.max(...included);
  const bins: VolumeProfileBin[] = volumes.map((volume, index) => ({
    low: low + index * step,
    high: low + (index + 1) * step,
    volume,
    inValueArea: included.has(index),
  }));
  const pocLow = bins[pocBin]!.low;
  const pocHigh = bins[pocBin]!.high;
  const val = bins[firstIncluded]!.low;
  const vah = bins[lastIncluded]!.high;
  const tickVolume = options.tickVolume === true;
  return {
    bins,
    poc: (pocLow + pocHigh) / 2,
    pocBin,
    pocLow,
    pocHigh,
    vah,
    val,
    valueAreaHigh: vah,
    valueAreaLow: val,
    totalVolume,
    tickVolume,
    volumeLabel: volumeLabel(tickVolume),
  };
}

/** VWAP accumulated from the first candle at or after `anchorTime`. */
export function anchoredVwap(candles: readonly CandleData[], anchorTime: number): IndicatorPoint[] {
  const start = candles.findIndex((candle) => candle.time >= anchorTime);
  if (start < 0) return [];
  return vwap(candles.slice(start));
}

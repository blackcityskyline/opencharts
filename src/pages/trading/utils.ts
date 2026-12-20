import type { CandlestickData, Time } from "lightweight-charts";
import type { CandleData } from "../../lib/indicators.ts";
import { KNOWN_CURRENCIES, timeframeMeta } from "./constants.ts";
import type { Timeframe } from "./constants.ts";

/** Decimal places needed to represent a positive tick size. */
export function tickSizeDecimals(tickSize: number | string): number {
  const value = typeof tickSize === "number" ? tickSize : Number(tickSize);
  if (!Number.isFinite(value) || value <= 0) return 0;
  let decimals = 0;
  let scaled = value;
  while (decimals < 12 && Math.abs(scaled - Math.round(scaled)) > 1e-9) {
    scaled *= 10;
    decimals += 1;
  }
  return decimals;
}

/** Derive pip (decimal) precision from symbolInfo.tickSize or symbol name */
export function getPipDigits(
  symbolInfo?: { tickSize?: number | string },
  symbolName?: string,
): number {
  const symbolDecimals = _symbolNameDecimals(symbolName);
  if (symbolInfo?.tickSize) {
    const tickDecimals = tickSizeDecimals(symbolInfo.tickSize);
    // Use the higher of tick-derived or symbol-name-derived so forex pairs
    // (tickSize=0.0001) still show 5 decimal places instead of 4.
    return Math.max(tickDecimals, symbolDecimals, 2);
  }
  return symbolDecimals;
}

function _symbolNameDecimals(symbolName?: string): number {
  if (!symbolName) return 5;
  const n = symbolName.toUpperCase();
  if (n.includes("JPY") || n.includes("XAU") || n.includes("GOLD")) return 3;
  if (n.includes("BTC") || n.includes("ETH")) return 2;
  if (n.includes("US30") || n.includes("SPX") || n.includes("NAS") || n.includes("DAX")) return 2;
  return 5;
}

/**
 * Convert a `#rgb`/`#rrggbb` color to the bare `H S% L%` triplet the theme
 * custom properties expect (`hsl(var(--card))`). `null` for anything else, so
 * callers can keep the theme default.
 */
export function hexToHslTriplet(hex: string): string | null {
  const raw = hex.trim().replace(/^#/, "");
  const full = raw.length === 3 ? raw.split("").map((c) => c + c).join("") : raw;
  if (!/^[0-9a-f]{6}$/i.test(full)) return null;
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(full.slice(i, i + 2), 16) / 255) as [
    number,
    number,
    number,
  ];
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) / 2;
  const d = max - min;
  if (d === 0) return `0 0% ${round1(l * 100)}%`;
  const s = d / (1 - Math.abs(2 * l - 1));
  const sector = max === r ? ((g - b) / d + 6) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  const h = (sector * 60 + 360) % 360;
  return `${Math.round(h)} ${round1(s * 100)}% ${round1(l * 100)}%`;
}

function round1(n: number): number {
  return Math.round(n * 10) / 10;
}

/**
 * Spread in pips. Five- and three-decimal FX quotes (EURUSD 1.10000, USDJPY
 * 150.000) price one pip at the preceding decimal, so their point precision is
 * one digit finer than the pip; other instruments use the quote precision.
 */
export function spreadInPips(bid: number, ask: number, priceDigits: number): number {
  const pipDigits = priceDigits === 5 || priceDigits === 3 ? priceDigits - 1 : priceDigits;
  return (ask - bid) * 10 ** pipDigits;
}

/** Get the minMove for lightweight-charts priceFormat from pip digits */
export function getMinMove(pipDigits: number): number {
  return Number((1 / Math.pow(10, pipDigits)).toFixed(pipDigits + 1));
}

/** Parse timestamp to unix seconds */
export function toUnixSeconds(ts: number | string | Date): number {
  if (typeof ts === "number") return ts > 1e12 ? Math.floor(ts / 1000) : ts;
  return Math.floor(new Date(ts).getTime() / 1000);
}

/** Normalise a numeric timestamp to unix milliseconds (accepts seconds or ms) */
export function toUnixMs(ts: number): number {
  return ts > 1e12 ? ts : ts * 1000;
}

/**
 * Convert candles for the indicator lib, attaching the volume series by time
 * (chart candles carry no volume — it is drawn as its own series).
 */
export function toIndicatorCandles(
  candles: CandlestickData<Time>[],
  volumes: readonly { time: Time | number; value: number }[] = [],
): CandleData[] {
  const byTime = new Map<number, number>();
  for (const point of volumes) byTime.set(point.time as number, point.value);
  return candles.map((c) => ({
    time: c.time as number,
    open: c.open,
    high: c.high,
    low: c.low,
    close: c.close,
    volume: byTime.get(c.time as number) ?? 0,
  }));
}

/** Format seconds remaining as `Ns` below a minute, then M:SS or H:MM:SS. */
export function formatCountdown(totalSec: number): string {
  const whole = Math.max(0, Math.floor(totalSec));
  // A day or more cannot be read as a clock, so it switches to `2d 05h`.
  if (whole >= 86_400) {
    const d = Math.floor(whole / 86_400);
    const h = Math.floor((whole % 86_400) / 3600);
    return `${d}d ${String(h).padStart(2, "0")}h`;
  }
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(s).padStart(2, "0");
  // Under an hour the leading `00:` is just wasted width in the price axis.
  return h === 0 ? `${mm}:${ss}` : `${String(h).padStart(2, "0")}:${mm}:${ss}`;
}

/** Extract currency codes from a symbol name */
export function extractCurrencies(symbol: string): string[] {
  const upper = symbol.toUpperCase().replace(/[^A-Z]/g, "");
  const found: string[] = [];
  for (const c of KNOWN_CURRENCIES) {
    if (upper.includes(c)) found.push(c);
  }
  if (found.length === 0 && upper.length >= 6) {
    found.push(upper.slice(0, 3), upper.slice(3, 6));
  }
  return [...new Set(found)];
}

/** Return the candle-bucket start (unix seconds) for a given timestamp */
export function getCandleBucketTime(timestampMs: number, tf: Timeframe): number {
  const ms = timeframeMeta(tf).seconds * 1000;
  if (ms <= 0) return Math.floor(timestampMs / 1000);
  return Math.floor((Math.floor(timestampMs / ms) * ms) / 1000);
}

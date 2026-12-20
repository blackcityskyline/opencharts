#!/usr/bin/env node
/**
 * Generates `server/fixtures/indicators/cases.json` (ROADMAP 56.7).
 *
 * The fixture is the *JS* answer: `src/lib/indicators.ts` is the chart's own
 * implementation, so a Rust accelerator that matches these numbers to
 * `oc_core::indicators::TOLERANCE` is allowed to stand in for it. The bars are
 * synthetic and deterministic, so the file is reproducible:
 *
 *   node scripts/gen-indicator-fixtures.mjs
 */
import { build } from "esbuild";
import { writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function bars(count) {
  let seed = 20261213;
  const next = () => (seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31;
  const out = [];
  let close = 1.1;
  for (let i = 0; i < count; i += 1) {
    // The branches the arithmetic has and a random walk never reaches: a
    // zero-volume prefix (VWAP falls back to the typical price) and a flat
    // stretch (RSI 50, stochastic 50). Both are pinned by the fixture.
    // A flat, zero-volume open: the RSI seed window (15 bars) is all-flat, so
    // its first value is the neutral 50, and VWAP has no volume to divide by.
    if (i < 16) {
      out.push({ time: 1_700_000_000 + i * 60, open: 1.1, high: 1.1, low: 1.1, close: 1.1, volume: 0 });
      close = 1.1;
      continue;
    }
    const open = close;
    close = Math.round((open + (next() - 0.5) * 0.004) * 1e5) / 1e5;
    // A flat bar inside the random walk would make the high/low equal by luck;
    // the explicit block above is what covers the zero range.
    const high = Math.round((Math.max(open, close) + next() * 0.001) * 1e5) / 1e5;
    const low = Math.round((Math.min(open, close) - next() * 0.001) * 1e5) / 1e5;
    out.push({
      time: 1_700_000_000 + i * 60,
      open,
      high,
      low,
      close,
      volume: Math.round(next() * 1_000) + 1,
    });
  }
  return out;
}

export async function indicatorFixtureText() {
  const bundled = await build({
    stdin: {
      contents: `export * from ${JSON.stringify(resolve(root, "src/lib/indicators.ts"))};`,
      loader: "ts",
      resolveDir: root,
    },
    bundle: true,
    format: "esm",
    write: false,
    logLevel: "warning",
  });
  const mod = await import(`data:text/javascript;base64,${Buffer.from(bundled.outputFiles[0].text).toString("base64")}`);

  const CANDLES = bars(120);

  /** A `IndicatorPoint[]` as a full-length column, `null` in the warm-up. */
  function column(points) {
    const byTime = new Map(points.map((p) => [p.time, p.value]));
    return CANDLES.map((c) => (byTime.has(c.time) ? byTime.get(c.time) : null));
  }

  const cases = [
    { id: "SMA", params: { period: 20 }, series: { sma: column(mod.sma(CANDLES, 20)) } },
    { id: "SMA", params: { period: 5 }, series: { sma: column(mod.sma(CANDLES, 5)) } },
    { id: "EMA", params: { period: 20 }, series: { ema: column(mod.ema(CANDLES, 20)) } },
    { id: "RSI", params: { period: 14 }, series: { rsi: column(mod.rsi(CANDLES, 14)) } },
    { id: "ATR", params: { period: 14 }, series: { atr: column(mod.atr(CANDLES, 14)) } },
    {
      id: "MACD",
      params: { fast: 12, slow: 26, signal: 9 },
      series: {
        macd: column(mod.macd(CANDLES, 12, 26, 9).macd),
        signal: column(mod.macd(CANDLES, 12, 26, 9).signal),
        histogram: column(mod.macd(CANDLES, 12, 26, 9).histogram),
      },
    },
    {
      id: "BOLLINGER",
      params: { period: 20, stdDev: 2 },
      series: {
        upper: column(mod.bollingerBands(CANDLES, 20, 2).upper),
        middle: column(mod.bollingerBands(CANDLES, 20, 2).middle),
        lower: column(mod.bollingerBands(CANDLES, 20, 2).lower),
      },
    },
    {
      id: "STOCHASTIC",
      params: { k: 14, d: 3 },
      series: {
        k: column(mod.stochastic(CANDLES, 14, 3).k),
        d: column(mod.stochastic(CANDLES, 14, 3).d),
      },
    },
    { id: "VWAP", params: {}, series: { vwap: column(mod.vwap(CANDLES)) } },
  ];
  return `${JSON.stringify({ bars: CANDLES, cases }, null, 1)}\n`;
}

const out = resolve(root, "server/fixtures/indicators/cases.json");
async function main() {
  const text = await indicatorFixtureText();
  writeFileSync(out, text);
  const parsed = JSON.parse(text);
  console.log(`${parsed.cases.length} cases, ${parsed.bars.length} bars → ${out}`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main();

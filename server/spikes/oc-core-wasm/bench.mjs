// Browser half of the 56.12 measurement: the same wasm module, timed in
// Chromium through Playwright. `node bench.mjs` from the repository root (it
// borrows the root `node_modules` for Playwright) after `./build.sh`.
import fs from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(
  new URL("../../../package.json", import.meta.url).pathname,
);
const { chromium } = require("playwright");
const wasm = fs.readFileSync(
  new URL(
    "target/wasm32-unknown-unknown/release/oc_core_wasm_spike.wasm",
    import.meta.url,
  ),
);

const browser = await chromium.launch();
const page = await browser.newPage();
const timings = await page.evaluate(async (base64) => {
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  const { instance } = await WebAssembly.instantiate(bytes, {});
  const { alloc_bytes, indicator, memory } = instance.exports;
  const N = 100_000;
  const bars = new Float64Array(N * 6);
  let price = 1.1;
  for (let i = 0; i < N; i += 1) {
    price += Math.sin(i * 0.7) * 0.0002;
    bars.set(
      [1_700_000_000 + i * 60, price, price + 0.0003, price - 0.0003, price, 10],
      i * 6,
    );
  }
  const input = alloc_bytes(N * 6 * 8);
  const output = alloc_bytes(N * 8);
  new Float64Array(memory.buffer, input, N * 6).set(bars);
  const names = ["SMA", "EMA", "RSI", "ATR", "MACD", "BOLLINGER", "STOCHASTIC", "VWAP"];
  const result = {};
  for (let kind = 0; kind < names.length; kind += 1) {
    let best = Infinity;
    for (let run = 0; run < 5; run += 1) {
      const started = performance.now();
      indicator(kind, input, N, output);
      best = Math.min(best, performance.now() - started);
    }
    result[names[kind]] = Number(best.toFixed(2));
  }
  return result;
}, wasm.toString("base64"));
console.log(JSON.stringify(timings));
await browser.close();

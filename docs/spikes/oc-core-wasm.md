# oc-core indicators as WebAssembly (roadmap 56.12)

Spike only, no product change. Question: can `oc-core`'s indicator accelerators
be compiled to WebAssembly and replace their TypeScript twin in the browser, so
one implementation runs natively on the box and in the browser — and what does
that cost in bundle size, per-indicator time and build time?

Today the two implementations are deliberate twins: `server/crates/oc-core/src/indicators.rs`
and `src/lib/indicators.ts`, held together by the fixture test of 56.7
(`server/fixtures/indicators/cases.json`). The twin is verified, not accidental.
This spike measures what removing it would cost.

Throwaway harness: `server/spikes/oc-core-wasm/`, its own workspace like the
QuickJS spike, so the product workspace neither builds for wasm nor gains a
dependency. It exposes `oc-core`'s `compute` behind a C ABI (`alloc_bytes`,
`free_bytes`, `indicator`) and nothing else.

## What was measured

- 100 000 bars, synthetic OHLC (deterministic sine walk), every accelerated
  indicator with its default parameters.
- Best of five runs after one warm-up.
- Machine: Intel i7-3537U @ 2.00 GHz (the developer laptop, not the box), Rust
  1.99, `--release` with LTO, `codegen-units = 1`, `strip = true`.
- Browser: Chromium 1223 through Playwright 1.60, baseline wasm (no SIMD), the
  module instantiated with no imports.
- Native: the same functions linked into a release binary (`src/bin/bench.rs`).

Reproduce:

```bash
cd server/spikes/oc-core-wasm
./build.sh              # wasm size, gzip size, native timings
node bench.mjs          # the same module in Chromium (from the repo root)
```

## Numbers

| | |
|---|---|
| wasm, raw | **30 710 bytes** |
| wasm, gzip -9 | **11 225 bytes** |
| native build, cold (wasm target + oc-core + harness) | **33 s** |
| native build, warm | < 0.1 s |
| product bundle today | 77 % raw / 76 % gzip of 1250/380 KB |

Per indicator, 100 000 bars, milliseconds:

| Indicator | native | Chromium (wasm) | JS today (node, same machine) |
|---|---|---|---|
| SMA | 0.38 | 2.0 | not measured |
| EMA | 0.35 | 1.8 | 5.69 |
| RSI | 1.43 | 3.2 | 6.00 |
| ATR | 1.88 | 2.9 | not measured |
| MACD | 2.58 | 3.5 | not measured |
| Bollinger | 2.91 | 5.9 | not measured |
| Stochastic | 1.60 | 4.2 | not measured |
| VWAP | 1.01 | 2.0 | not measured |

The JS column is `src/lib/indicators.ts` under `tsx` in Node 26, same fixture
and period. It is the existing implementation, not a comparable hot path: it
builds one `IndicatorPoint` object per bar while the wasm writes `f64` columns
into a buffer the caller owns, so part of the gap is allocation, not maths.

The Chromium column is 1.5–6× the native one on the same code. Most of that is
the call, not the loop: the ABI here copies the whole bar array (4.8 MB for
100 000 bars) into a Rust `Vec<Bar>` on every call. A real integration would keep
the bars in wasm memory across calls; this spike deliberately did not, because
the point was the size of the module and the cost of the maths.

## What it would cost in the bundle

- As a separate asset (fetched once, cached): **11 KB gzip, 30.7 KB raw**, no
  change to the JS budget — 2.4 % of the 1250 KB raw ceiling if it were counted.
- Inlined as base64 in the JS bundle: +41 KB raw, which still fits the budget
  (945 + 41 of 1250 KB), but it defeats caching and lazy loading.
- Build: CI needs `rustup target add wasm32-unknown-unknown` and ~33 s of extra
  cold time per build; a warm cache makes it negligible. No new crate in the
  product workspace and no new dependency in `oc-core`.

## What a real step would still need

- `wasm-bindgen` or a hand-written ABI plus a JS wrapper: the C ABI here is a
  measurement harness, not an interface. Hand-written glue keeps the module at
  11 KB gzip; `wasm-bindgen` adds its own binding size.
- Shared memory for the bars, so a tick does not copy a year of M1 per call
  (see the spread between native and Chromium above).
- Panic and validation behaviour at the boundary: a NaN period, a zero-length
  array, a bar array shorter than the period. The TS twin returns NaN columns
  for these today; the wasm side must match, or the fixture test becomes useless.
- A decision on the custom-indicator sandbox. Compiling user code to WASM needs
  a toolchain outside the box, which 30.11 already ruled out; the roadmap keeps
  custom indicators as JS in the sandbox, and this spike does not change that.

## Decision

Deferred, and the numbers support deferring: the module is small (11 KB gzip as
an asset) and fast enough (1.5–6 ms per indicator over 100 000 bars against
5.7–6 ms for the TS twin), but it buys an implementation removal that the
fixture test already makes safe. The real cost is the boundary work above, not
the size. Revisit after M1, when the same indicator code is needed by
server-side scans as well as the chart.

# QuickJS for server-side scripts

Spike for roadmap 30.11. Question: can `ocd` run indicator scripts itself — for
24/7 alerts, background scans, notifications while the browser is closed — with
the runtime the terminal already ships?

Throwaway crate: `server/spikes/quickjs/`. It is its own workspace, so the `ocd`
build neither links QuickJS nor gains a dependency. Nothing from the spike is
imported by product code.

## What was measured

The bundle is the terminal's own `src/sdk/runtime.ts` (parser, `Runner`, `ta`,
`Series`, limits) wrapped in one callable function, minified by esbuild:
`server/spikes/quickjs/entry.ts` → `bundle.js`. No runtime code was rewritten
for the server.

- Input: `server/fixtures/sdk/btcusdt-5m.json`, the real Binance fixture, all
  2 000 bars.
- Script: `examples/sdk/ema-cross.js`, the reference script from
  `docs/INDICATOR_SDK.md`, run 20 times after one warm-up.
- Machine: Intel i7-3537U @ 2.00 GHz (the developer laptop, not the server),
  Rust 1.99, `--release` with LTO, `panic=abort`, stripped.

Reproduce:

```bash
cd server/spikes/quickjs
./build.sh                 # esbuild entry.ts → bundle.js, then cargo run --release
cargo build --release --bin plain   # the empty-binary baseline
```

## Numbers

| | |
|---|---|
| bundle | 20.5 KB (minified, one file, no imports) |
| binary, spike | 1 959 KB |
| binary, empty `fn main()` | 278 KB |
| QuickJS engine delta | **~1.68 MB** on the release binary |
| bundle load (`eval`) | 4.5 ms, once per runtime |
| ema-cross, 2 000 bars, QuickJS | **187.9 ms min / 194.9 ms median / 298.4 ms max** |
| ema-cross, same bundle under V8 (node, same machine) | 12.4 ms min / 18.8 ms median |
| memory limit 8 MB during a runaway allocation | `Error: out of memory`, caught, runtime reusable |
| interrupt handler, `while (true) {}` | stopped after **100.1 ms** with the handler's deadline |

Notes:

- QuickJS is ~10× slower than V8 on the same JS. That is the interpreter, not
  the script: 2 000 bars of a two-EMA loop is 195 ms of interpreter time.
- The runtime's own fuel counter cannot stop a pure JS loop — only the
  QuickJS interrupt handler can, and it did, at the deadline with no drift.
- A single 2000-bar run allocates well under the 64 MB limit; the 8 MB limit
  was chosen to make the out-of-memory path fire quickly, not as a sizing
  recommendation.
- The engine delta is the whole engine, including the bytecode compiler. It is
  large for a 1.6 GB box that also runs nginx, but it is a fixed cost, not a
  per-script one.

## Go / no-go

**Go, with a hard boundary.** Running scripts in `ocd` is viable:

1. 195 ms per script per 2 000 bars is acceptable for alerts that react to a
   closed bar, not for tick-level work. `ocd` should schedule script runs at
   bar close, not on every tick.
2. The safety knobs the browser gets from the Worker are available in-process:
   `set_memory_limit` and `set_interrupt_handler`, both verified above. The fuel
   counter alone is not enough.
3. 1.7 MB of binary and 20 KB of script code per runtime are cheap; one runtime
   should be reused across runs, with a fresh context (or a fresh interpreter
   state) per script so one script's globals cannot leak into another.

What this spike did **not** settle: where the script sandbox boundary is on the
server (QuickJS in-process is not a security boundary like the browser's opaque
origin — scripts would be authored by the owner, so that may be acceptable), how
alerts reach a closed browser (push vs. the existing kv/websocket path), and
whether the CPU budget on the 1.6 GB box can take a script per symbol at bar
close. Those belong in the step that actually implements server-side scripts.

## Decision for roadmap 73.8 (2026-12-26)

The spike supports the technical feasibility of running scripts at bar close with
QuickJS in-process, with memory and interrupt deadlines as hard boundaries. It
also leaves open the three questions that need a product decision before code:
where the sandbox boundary sits, how alerts reach a closed browser, and what CPU
budget the box can spare. The roadmap says the planner writes the go/no-go and
the implementation step in section 73; no such planner step exists. Therefore
73.8 closes as this decision record with **no code**: server-side script alerts
are not implemented, and a future planner step must settle the sandbox,
delivery and CPU budget before starting one.

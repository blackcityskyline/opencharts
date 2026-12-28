# Indicator SDK — API v1

The precise contract of an indicator script. Written for people **and for LLMs
that translate Pine or write new indicators**: keep this file the single source of
truth and copy it whole into a prompt. Runtime: `src/sdk/` (pure TypeScript, no DOM).

## A complete example

```js
indicator({
  id: "tt.ema-cross",
  name: "EMA cross",
  version: "1.0.0",
  overlay: true,
  inputs: {
    fast: input.int(9, { min: 1, label: "Fast" }),
    slow: input.int(21, { min: 2, label: "Slow" }),
    up: input.color("#0ecb81"),
    down: input.color("#f6465d"),
  },
  plots: {
    fast: { title: "Fast EMA", kind: "line", color: "#f0b90b", width: 1 },
    slow: { title: "Slow EMA", kind: "line", color: "#2962ff", width: 2 },
  },
  alerts: { cross: { title: "EMA cross" } },

  setup(c) {                                  // once per full run
    const fast = c.ta.ema(c.close, c.inputs.fast);
    const slow = c.ta.ema(c.close, c.inputs.slow);
    return { fast, slow, up: c.ta.crossover(fast, slow) };  // a Series of 0/1
  },
  bar(c, s) {                                 // once per bar, oldest → newest
    c.plot("fast", s.fast.at(0));
    c.plot("slow", s.slow.at(0));
    if (s.up.at(0) === 1) {
      c.mark({ shape: "arrowUp", position: "belowBar", color: c.inputs.up });
      c.alert("cross", "Fast EMA crossed above slow EMA");
    }
  },
});
```

Rules the example shows: `indicator(...)` is the only top-level call; derived series
and `c.ta.*` are created in `setup` and read in `bar`; every per-bar output goes
through `c.*`; a script has **no other globals** (no `window`, `fetch`, `Date`,
`Math.random`, `setTimeout`).

## Execution model

- Bars are processed oldest → newest. `bar(c, s)` runs once per bar.
- **The last bar may still be forming.** Each update of it re-runs `bar` for that
  bar after the runtime has **rolled back** everything the previous run of that bar
  did: series values, `c.var` cells, plots, markers, drawings. When the next bar
  opens, the previous one is committed. Scripts never see their own earlier
  provisional values.
- **History never fires alerts.** The initial run over history returns no alert
  events; only updates of the live bar can.
- There is no way to read the future: `at(k)` for `k > 0` is `k` bars **back**,
  `at(0)` is the current bar, anything not available is `NaN`.
- `NaN` is the gap value: plots skip it, `ta` functions propagate it as Pine's `na`
  does (documented per function).

## Context `c`

| member | meaning |
|---|---|
| `c.i`, `c.time` | bar index (0 = oldest loaded) and bar open time, epoch ms |
| `c.open .high .low .close .volume .hl2 .hlc3 .ohlc4` | `Series` |
| `c.isLast`, `c.isForming` | this is the newest bar / the newest bar is not closed yet |
| `c.symbol`, `c.timeframe`, `c.tickSize` | read-only chart facts |
| `c.inputs` | resolved input values (validated, defaults applied) |
| `c.ta.*` | stateful indicators, **`setup` only**, return a `Series` |
| `c.derive(fn)` | `setup` only: a `Series` whose value per bar is `fn(c)` (a number) |
| `c.var(initial)` | `setup` only: `{ value }` that survives bars, committed/rolled back as above |
| `c.request(tf, opts?)` | `setup` only: higher-timeframe series (below) |
| `c.plot(key, value, opts?)` | value for a declared plot at this bar; `opts.color` overrides |
| `c.hline(price, opts?)` | horizontal level (`color`, `title`, `lineStyle`) |
| `c.bg(color)` | background colour of this bar |
| `c.mark(opts)` | marker: `shape`, `position`, `color`, `text`, `size`, optional `time` (defaults to the current bar; use it to mark a confirmed pivot bar) |
| `c.draw.box/line/label(opts)` | drawing object; returns a handle with `.set(opts)` and `.remove()` |
| `c.alert(key, message?, opts?)` | fire a declared alert; `opts.freq`: `"oncePerBar"` (default), `"onBarClose"`, `"everyTick"` |
| `c.log(...)` | bounded debug log (kept in the result, never printed) |

### Series

`s.at(k=0)`, `s.length`, plus `s.min(n)` / `s.max(n)` helpers over the last `n`
bars (NaN-aware). Series are read-only for scripts.

### `ta` (v1)

`sma ema rma wma rsi atr tr stdev highest lowest change crossover crossunder
cross` — each takes a `Series` (or a number where it makes sense) and a length and
returns a `Series`. Semantics match `src/lib/indicators.ts` on committed bars, which
is also the golden oracle for the tests. `crossover/crossunder/cross` return 1 or 0.

### Drawings

```js
const zone = c.draw.box({ time1, price1, time2, price2, color: "#0ecb8133",
  borderColor: "#0ecb81", extendRight: true, text: "FVG" });
zone.set({ time2: c.time });   // update later
zone.remove();
```

`line`: `time1 price1 time2 price2 color width lineStyle extendRight`.
`label`: `time price text color position`. Every drawing accepts an explicit
`id`; when omitted the runner assigns an id anchored to its bar and call order
(`box@<bar time>#<index>`, the same for `line` and `label`) so a hand
hide/recolour override keyed by that id survives loading more or less history
and changes to earlier bars. Limit: 500 objects per kind; the oldest are evicted first. Objects
created or changed in a bar that are re-run are undone first.

### Higher timeframes

```js
setup(c) { return { h1: c.request("1h") }; }          // closed H1 bars only
bar(c, s) { c.plot("h1close", s.h1.close.at(0)); }    // last CLOSED H1 close
```

`c.request(tf, { forming: true })` also exposes the forming higher-timeframe bar
(repaints, documented as such). `s.h1` has `open high low close volume time`
`Series`; `at(0)` is the bar in effect now and **never a bar that had not closed
at the current base bar's time** unless `forming` is set. The series advances once
per higher-timeframe bar, so `at(1)` is the previous H1 bar (not twelve 5m bars
back), and `c.ta.ema(s.h1.close, 9)` is the H1 EMA. v1 supports fixed timeframes up
to `1d`; `1w`/`1M` come later.

## Declarations

- `inputs`: `input.int(def, {title|label, min, max, step, group})`,
  `input.float(...)`, `input.bool(def, {title|label, group})`,
  `input.string(def, {title|label, options:[…], group})`,
  `input.color(def, {title|label, group})`, `input.timeframe(def, {title|label, group})`,
  `input.source(def, {title|label, group})` (`"close" "open" "high" "low"
  "hl2" "hlc3" "ohlc4" "volume"`). The settings form is rendered from the
  script's declarations (including groups and bounds) and each instance stores
  its own values.
- `plots`: key → `{ title, kind: "line"|"histogram"|"columns", color, width,
  lineStyle }`. Declared plots get a Style tab with colour, width and
  visibility controls; overrides persist per instance and are pruned when a
  rerun no longer emits that plot.
- `alerts`: key → `{ title }`. `c.alert` with an undeclared key is an error.
- `overlay: true` draws on the price pane, otherwise in its own pane below.

## Limits (defaults, per script instance)

| | |
|---|---|
| history | 5000 bars (`maxBars` up to 20000) |
| time | 1000 ms for a full run, 50 ms for an update |
| memory | 64 MB (server host) |
| plots | 32; objects per drawing kind 500; markers 2000; alerts per update 20 |
| log | 200 lines of 200 chars |

A breach stops the script with a `limit` error (`{kind, message, line?, bar?}`); a
compile or runtime exception gives `{kind:"compile"|"runtime", message, line,
column, bar}`. The terminal shows the error on the indicator and does not re-run
until the source or inputs change.

## Result shape (host side)

```ts
interface ScriptResult {
  plots: Record<string, Array<[time: number, value: number, color?: string]>>;
  hlines: Level[]; markers: Marker[]; bg: Array<[time: number, color: string]>;
  boxes: Box[]; lines: Line[]; labels: Label[]; // each carries id
  alerts: AlertEvent[];     // only from live updates
  logs: string[]; error?: ScriptError;
  plotDeclarations?: Record<string, PlotDeclaration>;
  inputDeclarations?: Record<string, InputDeclaration>;
}
```

## TypeScript authoring (56.5b)

A script may be TypeScript as well as JavaScript: both are stored as text and
the runtime strips types before compiling, **without type-checking**. Enums,
generics, type-only imports, annotations and `satisfies` are erased; decorators
are refused with a clear message. Plain `.js` sources pass through unchanged,
and a type error never stops a run.

The same pure stripper runs in the browser sandbox and the server's QuickJS
host, so the same source produces byte-identical JavaScript in both. The
audit trail keeps the hash of the source and of the stripped output in each
experiment record (`strategy.sourceHash` and `strategy.strippedHash`). Error
lines point at the line in the source the author wrote, not the generated JS.

`sdk.d.ts` is generated from `src/sdk/*.ts` by `node scripts/gen-sdk-dts.mjs`
and versioned as **SDK API v1** (`SDK_API_VERSION`). The editor completions
and these examples use the same declaration file.

For a separate review before running over history, MCP `script_check`
(`{ "source": "..." }`) returns `{ ok, diagnostics }` with line and column
locations; it is read-only and never gates a run. `script_test` still accepts
TypeScript source and reports runtime errors with original source lines.

## Translating from Pine (for LLMs)

- `ta.ema(close, 14)` → `c.ta.ema(c.close, 14)` created once in `setup`.
- `close[1]` → `c.close.at(1)`; `na` → `NaN`; `nz(x)` → `Number.isNaN(x) ? 0 : x`.
- `var x = 0` → `const x = c.var(0)` in `setup`, then `x.value`.
- `plot(x, "title")` → declare in `plots`, then `c.plot("key", x)`.
- `box.new/line.new/label.new` → `c.draw.box/line/label`; `box.delete` → `handle.remove()`.
- `request.security(sym, "60", close)` → `c.request("1h")`, `.close.at(0)`
  (closed bars; pass `{forming:true}` to repaint like Pine's default).
- `alertcondition(cond, "t")` → declare the alert, `if (cond) c.alert("key")`.
- `strategy.*` has no equivalent in v1.
- Always validate a translation: run both on the same candles and compare plots.


## Authoring over API and MCP

An API token is an agent identity. `script_list` and `script_get` read the
caller's scripts; `script_save_draft` creates or appends a draft version with
`author = agent:<token id>` and never moves the applied pointer; `script_test`
runs the source (or a stored version) in the QuickJS sandbox over archive
candles and returns `ok`, errors with their bar numbers, and a summary of
plots, alerts and drawings. `script_apply` only records a pending request with
a diff; the owner confirms it in the terminal (`GET /api/scripts/apply-requests`,
`POST /api/scripts/apply-requests/{id}/confirm`), and only then does the chart
run the new version. A token cannot apply a version, delete a script or
version, or read another user's script.

## Common errors and fixes

| error | why it happens | fix |
|---|---|---|
| `undeclared plot` or `undeclared alert` | `c.plot("x", …)` / `c.alert("x")` names a key missing from the declaration | add `x` under `plots` or `alerts` at the top of the indicator |
| `c.ta.*` fails before the first bar | an indicator was created inside `bar` instead of `setup` | create every `c.ta.*`, `c.derive` and `c.request` in `setup`, read it in `bar` |
| `not available in the sandbox` | the script touched `window`, `document`, `fetch`, timers or another page global | use only the SDK context `c`; scripts are pure and never do I/O |
| `NaN` gaps in a plot | a lookback was shorter than the requested length, or a division by zero happened | guard with `Number.isNaN(x)` or write a neutral value; plots skip `NaN` |
| `limit` error at a bar | too many drawings/log lines, or the run exceeded the time/memory budget | keep the per-bar work linear and bounded; respect the listed limits |
| `compile` error with line/column | the source is not valid JavaScript or declares no `indicator({...})` | fix the line named in the error, keep `indicator(...)` as the only top level call |

## Worked examples

Each example is a complete script; `script_test` runs it in the sandbox over archive candles.

### 1. EMA line

```js
indicator({
  id: "examples.ema",
  name: "EMA line",
  overlay: true,
  inputs: { length: input.int(2, { min: 1, max: 50, label: "Length" }) },
  plots: { ema: { title: "EMA", kind: "line", color: "#0ecb81", width: 2 } },
  setup(c) { return { ema: c.ta.ema(c.close, c.inputs.length) }; },
  bar(c, s) { c.plot("ema", s.ema.at(0)); },
});
```

### 2. Fast and slow averages

```js
indicator({
  id: "examples.cross",
  name: "Fast and slow averages",
  overlay: true,
  plots: {
    fast: { title: "Fast", kind: "line", color: "#f0b90b" },
    slow: { title: "Slow", kind: "line", color: "#2962ff" },
  },
  alerts: { cross: { title: "Average cross" } },
  setup(c) {
    const fast = c.ta.sma(c.close, 2);
    const slow = c.ta.sma(c.close, 3);
    return { fast, slow, up: c.ta.crossover(fast, slow) };
  },
  bar(c, s) {
    c.plot("fast", s.fast.at(0));
    c.plot("slow", s.slow.at(0));
    if (s.up.at(0) === 1) {
      c.alert("cross", "Fast crossed above slow");
    }
  },
});
```

### 3. High/low envelope

```js
indicator({
  id: "examples.envelope",
  name: "High/low envelope",
  overlay: true,
  plots: {
    high: { title: "High", kind: "line", color: "#0ecb81" },
    low: { title: "Low", kind: "line", color: "#f6465d" },
  },
  setup(c) {
    return {
      high: c.ta.highest(c.high, 2),
      low: c.ta.lowest(c.low, 2),
    };
  },
  bar(c, s) {
    c.plot("high", s.high.at(0));
    c.plot("low", s.low.at(0));
  },
});
```

### 4. Volatility band

```js
indicator({
  id: "examples.band",
  name: "Volatility band",
  overlay: true,
  plots: { sigma: { title: "StdDev", kind: "line", color: "#9c27b0" } },
  setup(c) { return { sigma: c.ta.stdev(c.close, 2) }; },
  bar(c, s) { c.plot("sigma", s.sigma.at(0)); },
});
```

### 5. Coloured bars and a level

```js
indicator({
  id: "examples.level",
  name: "Coloured bars and a level",
  overlay: true,
  plots: { close: { title: "Close", kind: "line", color: "#2196f3" } },
  setup(c) { return { seen: c.var(0) }; },
  bar(c, s) {
    c.plot("close", c.close.at(0));
    if (s.seen.value === 0) {
      c.hline(1.1, { title: "Reference", color: "#9e9e9e", lineStyle: "dashed" });
      s.seen.value = 1;
    }
    c.bg(c.close.at(0) >= c.open.at(0) ? "#0ecb8120" : "#f6465d20");
    c.mark({ shape: "circle", position: "aboveBar", color: "#2196f3", text: "bar" });
  },
});
```

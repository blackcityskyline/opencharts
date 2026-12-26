# Strategy SDK

One strategy source runs unchanged in replay, backtest, a Paper Lab account and
(later) live. It decides; the host executes. This page is the contract; the
design is `docs/design/STRATEGY_API.md`.

## TypeScript

Strategy sources may be TypeScript; the runtime strips types (not checks) with
the same pure function as indicator scripts, and keeps original source lines
in runtime errors (`report.error.line`). Merge requests and backtest records
keep both `strategy.sourceHash` and `strategy.strippedHash`. Use
`script_check` over MCP for diagnostics before running over history; see
`docs/INDICATOR_SDK.md` and the generated `src/sdk/sdk.d.ts` (API v1).

## Shape

```js
strategy({
  id: "tt.example",
  name: "Example",
  version: "1.0.0",
  timeframes: ["M5", "H1"],
  inputs: { riskPct: input.float(0.5, { min: 0.05, max: 5 }) },
  init(c) { c.state.armed = false; },
  onStep(c, step) { /* every step; cheap work only */ },
  onBarClose(c, tf) { /* a declared timeframe just closed */ },
  onOrderEvent(c, e) { /* accepted, filled, rejected, cancelled, stop/take hit */ },
  onEnd(c) { /* once, at the end */ },
});
```

`strategy(...)` is the only top-level call. The sandbox is the indicator SDK's:
no `window`, `fetch`, `Date`, `Math.random`, timers. `c.random()` is seeded from
the run; the same source, inputs, data, costs and seed produce the same trades.

## Rules

1. **Nothing after the cursor exists.** The host only holds bars up to the
   current step. Asking for the next bar throws `access_after_cursor` and ends
   the run.
2. **A decision at step t acts at t+1 at the earliest.** Orders are queued; a
   market order fills at the next step's open, a limit or stop when a later step
   reaches its price. Replacing bars after step k with garbage changes no trade
   up to step k.
3. **Same inputs, same trades.** No clock, no network, no unseeded randomness.

## Context

| Member | Meaning |
|---|---|
| `c.now` | cursor time, epoch seconds |
| `c.step` | step length in seconds |
| `c.symbol`, `c.spec` | instrument and its tick/lot/contract specification |
| `c.price`, `c.bid`, `c.ask` | last step's close, and quote when the source has one |
| `c.bars(tf, n)` | closed bars, newest last; `tf` must be the step or declared |
| `c.forming(tf)` | the bar being built from the steps so far |
| `c.ta` | the indicator SDK's `ta` functions, incremental per call site |
| `c.indicator(name)` | a host-computed column at the cursor (noon in the browser, accelerators on the box) |
| `c.series(name)` | `open`, `high`, `low`, `close`, `volume`, `hl2`, `hlc3`, `ohlc4`, cursor-bounded |
| `c.account` | read-only equity, balance, margin, positions, orders, day result |
| `c.calendar` | `upcoming(minutes)`, `recent(minutes)`; `actual` is `null` until the event's time |
| `c.session` | session name, minutes since open and to close |
| `c.symbols.get(id).bars(tf, n)` | a second instrument from `config.symbols`; `symbol_unavailable` otherwise |
| `c.state` | JSON object kept between steps and snapshots (64 KB cap) |
| `c.random()`, `c.log()`, `c.plot()`, `c.mark()` | seeded random, capped log, chart output |

## Orders

```js
const id = c.order({
  side: "long",            // "long" | "short"
  type: "market",          // "market" | "limit" | "stop" | "stopLimit"
  size: 0.5,               // lots, or:
  riskPct: 1,              // percent of equity, needs `stop`
  price: 1.1000,           // limit/stop trigger
  limit: 1.0995,           // stop-limit only
  stop: 1.0950,
  take: 1.1100,
  tag: "breakout",
  expiresSteps: 10,
});
```

`stop` and `take` become a linked bracket once the order fills. `c.oco([a, b])`
cancels the other order when one fills. Position actions: `c.close(id, { fraction })`,
`c.closeAll(symbol?)`, `c.modify(id, { stop, take, price })` (`price` moves a working order's trigger),
`c.breakEven(id, { offsetTicks })`,
`c.trail(id, { ticks } | { atr: { period, mult } })`, `c.exitAt(id, time)`.

When one step touches both stop and take, the worst case wins (the stop); the
stop is also checked before a time exit on the same step. Trailing and
break-even run on the step's close, never on an intrabar extreme the script has
not seen. A position filled during a step is bracketed from the next step on,
because the step's range also contains prices from before its fill.

## Refusals

Every refusal is an `onOrderEvent({ kind: "rejected", rule, message })` and a
counter in the run report:

| Rule | Meaning |
|---|---|
| `invalid_order` | bad field or missing price |
| `symbol_spec` | below minimum, above maximum, off the lot grid, or unsizeable |
| `max_lots_per_order` | over the account's per-order cap |
| `max_open_lots` | would exceed the account's open exposure |
| `max_daily_loss` | the day's loss limit is reached |
| `margin` | not enough free margin |
| `symbol_not_allowed` | the account may not trade it |
| `account_state` | paused, closed, kill switch or outside trading hours |
| `per_step_order_cap` | more than 20 orders in one step |
| `access_after_cursor` | read future data; ends the run |
| `budget` | CPU, memory, state or per-run order cap; ends the run |
| `unsupported_in_mode` | reserved for the live-account gate (56.7); not emitted yet |

## Budgets

Per step: 50 ms of CPU by default (configurable, hard maximum 1 s), counted by
the host and checked on every context call, so a loop that keeps calling `c`
ends with `budget`. Per run: an approximate 64 MB output footprint, a 64 KB JSON
state cap (measured in UTF-8 bytes, non-JSON values refused) and 100 000 orders.
Exceeding any of them ends the run with `budget` and a partial report.

This host runs in the current realm. A loop that never calls `c` (for example
`while (true) {}`) cannot be stopped here; the browser Worker and the server
runner of 56.7 own that boundary, and the strategy host is not wired into either
yet.

## Running

```ts
import { runStrategy } from "../sdk/strategy/run.ts";

const report = runStrategy(source, {
  symbol: "EURUSD",
  stepSeconds: 60,
  // Optional per-run override; omitted uses spec.rolloverAnchor, else calendar_day.
  anchor: "calendar_day",
  steps,                  // StrategyStep[] in time order
  spec,
  account,
  limits,
  seed: 1,
  calendar,
  session,
  inputs: { riskPct: 0.5 },
});
```

`report.fills`, `report.orders`, `report.events`, `report.state` and
`report.error` are the run record. `report.state` and `report.execution` (the
port snapshot, pending intents and the order counter) can be passed back as
`state` and `execution` with the remaining steps to continue a run, including a
run that holds a position or a working order. `init` runs on every entry,
including a resumed one: put anything that must survive a resume in `c.state`.

A host that owns a long pass passes `progress`: `every` (default 500),
`onStep(done, total)` and `cancelled()`. The loop polls them between steps, so
a cancel ends the run with `report.cancelled = true`, cancels intents that have
no t+1 left and keeps the partial report.

The box's runner (ROADMAP 56.7) is that host: it evaluates this same module in
QuickJS from the committed bundle `server/assets/strategy-host.js`, queued and
cancellable. Parity with the chart is the bundle, not a second implementation.

The report's `trades` are the closed position slices of the port: entry, exit,
lots, both times, the range the trade covered (`mfe`/`mae`, distances from the
entry in price units, taken from each bar's high and low) and `risk`, the
distance from the entry to the first stop the strategy attached. Commission is
per deal: a slice that opened and closed pays it twice, as the port's balance
does. The box records the slices with the run (56.8), turns `risk` into R, and
can copy them into the journal with `source=backtest` and the run id.

A run may also be handed whole indicator columns (`config.indicators`, keyed by
name, indexed like `steps`); `c.indicator("SMA")` reads the value at the cursor
and throws `indicator_not_accelerated` for a name the host did not compute. The
box fills those from the Rust accelerators. Columns are data, not a second API:
anything not accelerated is computed with `c.ta`.

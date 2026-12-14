# Strategy API: design for step 56.5 (planner, 2026-12-13)

Status: **the design the agent implements**; where this file and a roadmap line disagree, this file wins for 56.5 and
the roadmap line is a summary. Any change to a rule here goes through the planner first.

## 0. Goal and non-goals

One strategy source runs unchanged in **replay** (human steps), **backtest** (machine steps), **lab** (a Paper Lab
account in real time, 52.x) and, much later, **live**. It decides; the host executes. Non-goals now: live trading,
multi-account strategies, portfolio-level optimisation, a visual builder.

## 1. The three rules that make results trustworthy

1. **Nothing after the cursor exists.** The host never hands the sandbox a bar, tick, calendar value or indicator value
   after the cursor. The refusal is structural (the data is not there), and a second check throws
   `access_after_cursor` if a script asks for an index that would need future data.
2. **A decision at step t acts at step t+1 at the earliest.** An order created while processing step t is queued; the
   host fills it at the **next** step's open (market) or when the next steps reach its price (limit, stop), with the
   costs of 56.6. A strategy can never fill at a price it has already seen, which removes the commonest source of
   flattering backtests.
3. **Same inputs, same trades.** No clock, no network, no unseeded randomness. The run is a pure function of
   (strategy source hash, inputs, data version hash, cost profile, seed, stepping rules of 56.3).

## 2. Shape of a strategy

```js
strategy({
  id: "tt.example",
  name: "Example",
  version: "1.0.0",
  timeframes: ["M5", "H1"],            // bar-close callbacks wanted; the step stays the finest data
  inputs: { riskPct: input.float(0.5, { min: 0.05, max: 5 }) },
  init(c)            { c.state.armed = false; },
  onStep(c, step)    { /* every step; cheap work only */ },
  onBarClose(c, tf)  { /* when a bar of a declared timeframe has just closed */ },
  onOrderEvent(c, e) { /* accepted, filled, partially filled, rejected, cancelled, stop hit, take hit */ },
  onEnd(c)           { /* once, at the end of a run */ },
});
```

Rules: `strategy(...)` is the only top-level call; the sandbox is the one of `docs/INDICATOR_SDK.md` (no `window`,
`fetch`, `Date`, `Math.random`, timers). `c.random()` is a seeded generator from the run config. Callbacks may be
omitted. `c.state` is a plain JSON object kept between steps and written into the run snapshot (size cap 64 KB,
refused above it), so a lab run can resume after a restart and a replay can be rebuilt.

Examples in `docs/STRATEGY_SDK.md` are written as TypeScript once 56.5b lands (the strategy API itself does not depend on
it: a strategy source is plain JavaScript until then, and stays valid afterwards).

## 3. What the context shows (`c`), all bounded by the cursor

- `c.now` (cursor time), `c.step` seconds, `c.symbol`, `c.spec` (tick size, lot step, contract size, currencies).
- `c.bars(tf, n)` closed bars only, newest last; `c.forming(tf)` the forming bar as built from the steps so far (the
  Stepper of 56.3, same object the chart shows); `c.price` last step's close, `c.bid` and `c.ask` when the source has them.
- `c.ta.*` and `c.series(...)` exactly as in the indicator SDK, computed on closed bars (and on the forming bar only
  through `c.forming`).
- `c.symbols.get(id).bars(tf, n)` for a second instrument, same cursor rule; unknown or unavailable symbol is an error
  `symbol_unavailable`, never an empty list.
- `c.account`: equity, balance, margin used, open positions, working orders, day result, **read only**.
- `c.calendar.upcoming(minutes)` and `c.calendar.recent(minutes)`: scheduled time, currency, impact, and
  forecast and previous (known in advance); **`actual` is `null` until the event's own time is at or before the
  cursor**. Same rule for any later data source.
- `c.session`: the session name, minutes since open and to close (sessions of 38.x).
- `c.log(text)`: capped (200 lines per run, 200 characters each); `c.plot` and `c.mark` as in the indicator SDK
  so a run can be drawn on the chart.

## 4. Orders (all go through the host, none execute inside the script)

- `c.order({ side, type, size | riskPct, price?, stop?, take?, tag?, expiresSteps? })` returns an order id.
  `type`: `market`, `limit`, `stop`, `stopLimit` (extra field `limit`).
- **Sizing:** `size` in lots, or `riskPct` of equity with a required `stop`; the lot size comes from the sizing
  function of 35.x (`oc_core::sizing`), with the symbol's lot step and minimum.
- **Bracket:** `stop` and `take` on an order become a linked pair once it fills.
- **OCO:** `c.oco([idA, idB])`: filling one cancels the other, at the next step boundary.
- **Position actions:** `c.close(positionId, { fraction })` (partial), `c.closeAll(symbol?)`, `c.modify(id,
  { stop, take, price })`, `c.breakEven(positionId, { offsetTicks })`, `c.trail(positionId, { ticks } | { atr: { period,
  mult } })`, `c.exitAt(positionId, time)` (time exit). Trailing and break-even are executed by the host on each
  step's closed values, never on the intrabar extreme the script has not seen.
- When one step's range touches both stop and take, the **same-step rule of 56.3** applies (`worst_case` by default).
- `tag` (a short string) is stored on the order and on its trades, so reports can group by it.

## 5. Limits and refusals, with stable names

Every refusal is an event `onOrderEvent({ kind: "rejected", rule, message })` and a counter in the run report. `rule` is
one of: `invalid_order` (bad field), `symbol_spec` (lot step, minimum, maximum), `max_lots_per_order`, `max_open_lots`,
`max_daily_loss`, `margin`, `symbol_not_allowed`, `account_state` (closed, disabled, kill switch), `per_step_order_cap`
(more than 20 orders created in one step), `access_after_cursor` (throws, ends the run), `budget` (CPU or memory, ends
the run), `unsupported_in_mode` (for example live while the account gate is closed). Lab limits are the account's own
52.x rules, by the rule's name, so a strategy that breaks them is told which one.

## 6. Budgets

Per step: CPU time cap (default 50 ms, configurable per run, hard maximum 1 s) and memory cap (default 64 MB), counted by
the host, not by the script. Exceeding either ends the run with `budget` and a partial report that says where it stopped.
Per run: maximum orders 100 000, maximum log lines 200.

## 7. Where the code lives

- `src/sdk/strategy/` (host in the existing worker/sandbox of the indicator SDK; the same host module runs under the
  server runner of 56.7). It owns the context, the queue of intents and the cursor guard.
- The **execution model is not here**: the host calls the shared model of 56.6 (spread, commission, swap, slippage,
  gaps, margin, rounding, conversion) through one narrow port (`submit(intents)`, `step(stepData)` returning fills and events).
  Until 56.6 exists the port uses the existing lab model of 52.3 behind the same port, and the swap to 56.6 changes no strategy.
- Documentation `docs/STRATEGY_SDK.md` is written from this file in the same step, with a complete example and the
  error table of section 5.

## 8. Tests that must exist

1. **Future-poison test (the important one):** run a strategy on a fixture; replace every bar after step k with garbage
   (NaN, huge values, reversed order) and run again; every intent and trade **up to step k must be identical**.
   Repeated for k at the start, in the middle and at a bar close of each declared timeframe.
2. Determinism: the same strategy twice gives byte-identical trade lists; a different seed changes only what `c.random`
   feeds.
3. Timing: an order made at step t never fills at step t's price; a market order fills at the next step's open plus costs
   (hand-computed); a limit order that was crossed on step t+1 fills at the limit or better per the model.
4. Order mechanics on fixtures: bracket, OCO (the second is cancelled), partial close fractions, break-even offset,
   trailing in ticks and in ATR, time exit, expiry.
5. Sizing: `riskPct` with a stop gives the lots of the sizing fixture; below the lot minimum is `symbol_spec`.
6. Limits: each rule of section 5 rejected by name on a lab-account fixture.
7. Calendar: `actual` is `null` before the event time and set from the step at or after it.
8. State: a snapshot round trip resumes to the same trades as an uninterrupted run; a state above 64 KB is refused.
9. Budgets: an infinite loop in `onStep` ends the run with `budget` inside the cap, host stays alive.
10. Parity: the same source on the browser host and on the server runner produces the same trades on one fixture.

## 9. Order of work for 56.5

(a) the context and cursor guard with the future-poison test; (b) the intent queue and timing rule; (c) order types,
bracket, OCO, partials; (d) sizing and limits; (e) state, budgets, calendar; (f) docs and the parity test. One commit
is allowed for the whole step, but the six parts are reviewed in this order and the first test is red before any code.

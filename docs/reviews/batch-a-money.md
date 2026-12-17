# Sweep batch A — money core (70.4, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a); it did not see the author's notes.
The reviewer reported a blocker set; every blocker was re-checked against the
source before a test was written.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 7 637 | 2 478 |
| after | 7 697 (+60) | 2 625 (+147) |

Separate test-file additions (not in the module count): `tests/trading_routes.rs`
+44 (one test).

Commit (`70.3(c)`): `8597694 refactor: sweep batch A`.

## Bug fixes (each its own red test first, own commit)

| Commit | Bug |
|---|---|
| `2ea47e0` | `costs::pick` compared the rule target with the raw order symbol; a rule written `EURUSD` never matched `ctrader:EUR_USD` and the order paid the class default. Both sides now reduce through `base_id`. |
| `524d717` | `BrokerEvent::Closed`/`Filled` carried the commission but not the swap; the journal wrote `swap: 0.0` for every event close, so the trade `net` and the daily-loss cap omitted overnight charges. |
| `f5e4d00` | `POST /api/trading/pin` verified `currentPin` without the five-in-ten-minutes lockout that `unlock`/`check_pin` enforce. It now runs `check_pin` on the request IP. |
| `40809a6` | `PaperBroker::place` replayed the stored ack for any seen key without comparing the intent, unlike the cTrader adapter; a retry with another side/size/price reported success. |
| `d4c0e2a` | The paper order route set no `ExecutionSpec`, so the venue lot grid was never enforced: 0.005 lots on a 0.01 grid filled. `submit` now loads the grid from `paper::lot_rules`. |
| `e060380` | `build_trade` folded every Entry/Add into `entry_avg` before walking exits, valuing a partial exit against an add that came later. It now tracks the running average. |
| `254e80f` | `CostModel.swap` (the switch that disables financing) was never read; `CostModel::swap` charged the rates regardless. |
| `4a654ad` | Test follow-up naming the new `swap` field in the cTrader fill-event match. |

## Findings

`action`: **fixed** (commit), **kept** (deliberate, with why), **rejected**
(not a defect, with why), **open** (real, deferred, with why).

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `oc-core/broker.rs:646-696` | money-bug | blocker | `conversion_of` is always 1.0: `set_conversion` has no production caller, so non-USD-quote P&L books directly into USD. | **open** — needs a cross-rate source and a place to read it per tick; larger than a sweep and not wired by a one-liner. |
| 2 | `ocd/trading.rs:244-257` | money-bug | blocker | `set_pin` bypassed the PIN failure throttle. | **fixed** `f5e4d00` |
| 3 | `oc-core/broker.rs:395-434` | money-bug | blocker | Close events carried no swap; journal wrote 0. | **fixed** `524d717` |
| 4 | `oc-core/broker.rs:1219-1250` | money-bug | blocker | Execution spec/leverage never set in production; lot grid unreachable. | **fixed (grid)** `d4c0e2a`; margin/leverage **open** — accounts have no leverage setting, loading a default would invent one. |
| 5 | `oc-core/broker.rs:1201-1211` | money-bug | blocker | Idempotency reuse returned stored ack without intent comparison. | **fixed** `40809a6` |
| 6 | `oc-core/broker.rs:1328-1366` | money-bug | blocker | `modify` applies lots/price without grid or margin check and silently ignores unsupported fields. | **open** — `place` is gated now; `modify` still needs the same check and an error for fields a position cannot hold. |
| 7 | `oc-core/journal.rs:228-260` | money-bug | blocker | `entry_avg` folded post-exit adds into earlier exits. | **fixed** `e060380` |
| 8 | `oc-core/costs.rs:374-385` | money-bug | blocker | `pick` ignored `base_id`. | **fixed** `2ea47e0` |
| 9 | `ocd/paper.rs:336-344` | money-bug | blocker | Save failure drops the drained events. | **rejected** — the journal is the same sqlite; delivering a fill the restart cannot reproduce would show a trade that vanishes. Both are lost together and the warning names it. |
| 10 | `oc-core/broker.rs:129-135` | money-bug | major | `CostModel.swap` flag ignored. | **fixed** `254e80f` |
| 11 | `oc-core/journal.rs:200-298` vs `broker.rs:192` | money-bug | major | `tick_value` unit defined two ways. | **kept** — paper currently passes `conversion_of = 1.0`, so the two agree in practice; the fix belongs with finding 1. |
| 12 | `oc-core/broker.rs:155-189` | money-bug | minor | Rollover cost condition uses UTC while nights use NY calendar. | **open** |
| 13 | `oc-core/broker.rs:864-873` | money-bug | minor | A take gapped through fills at market, not at the limit. | **open** |
| 14 | `oc-core/sizing.rs:216-223` | money-bug | minor | `FixedLots` floors silently to the grid. | **open** |
| 15 | `ocd/trading_api.rs:441-452` | money-bug | minor | An order on a cost profile overwrites swap rates with 0. | **kept** (already marked `ponytail` in code; profile has no per-side rate). |
| 16 | `oc-core/broker.rs:1069-1112` | other | minor | Netting flip books the commission against the old position id. | **open** |
| 17 | `oc-core/broker.rs:626-696` | dead | major | Test-only setters. | **partly resolved** by `d4c0e2a` for the execution spec; the rest stays for the tests. |
| 18 | `ocd/trading.rs:456-510` | dead | major | `require_trading` is not mounted. | **kept** — `tests/trading.rs` uses it as the guard contract; removing it would be a behaviour decision. |
| 19 | `ocd/trading.rs:171-185` | defensive | minor | `user_id IS NULL` matches any user's token. | **fixed** `e1a8180`, `d3990f3` |
| 20 | `oc-core/broker.rs:886-890` | defensive | minor | Unreachable `unwrap_or` in `close_price_of`. | **open** |
| 21 | `oc-core/lab.rs:210-217` | dead | minor | Duplicate `deal.ts >= start` filter. | **fixed** `8597694` (sweep) |
| 22 | `oc-core/lab.rs:31-42` vs `costs.rs:258` | duplicated | minor | Two HH:MM parsers. | **open** |
| 23 | `oc-core/broker.rs:581-593` vs `ocd/costs.rs:607` | duplicated | minor | Pip rule written twice. | **open** |
| 24 | `ocd/trading_api.rs:208-225` vs `oc-core/agent.rs:52` | duplicated | minor | Token caps enforced twice with different epsilons. | **open** |
| 25 | `oc-core/lab.rs:143` vs `sizing.rs:86` | duplicated | minor | Different `maxLots` tolerances. | **open** |
| 26 | `oc-core/broker.rs:736-779` | money-bug | minor | `reset` does not clear `seen`. | **open** |
| 27 | `ocd/costs.rs:433-453` | other | minor | `condition_stats` drops proxy rows from mixed buckets. | **open** |
| 28 | `ocd/costs.rs:939-944` | dead | minor | `remove` leaves `cost_rules` rows. | **open** |
| 29 | `ocd/manager.rs:46-77` | dead | minor | Unused `external_ref` argument. | **open** |
| 30 | `oc-core/sizing.rs:122-137` | dead | minor | `account_currency` never read. | **open** |
| 31 | `ocd/agent_trade.rs:509,528` | dead | minor | Double `sweep` in `confirm`. | **open** |
| 32 | `oc-core/sizing.rs:313-323` | weak-test | minor | Fixture-only assertions. | **kept** — removing would weaken; replacement is a 70.4 item. |
| 33 | `oc-core/stepper.rs:1105-1112` | weak-test | minor | "same anchor as the TS twin" never reads the twin. | **kept** |
| 34 | `oc-core/journal.rs:418-451` | weak-test | minor | Reference loop repeats the implementation. | **kept** |
| 35 | `ocd/manager.rs:300-318` | weak-test | minor | Asserts values the test set. | **kept** |
| 36 | `ocd/agent_trade.rs:1014-1024` | duplicated | nit | Copy of the core mode-ladder test. | **kept** |
| 37 | `ocd/lab.rs:17-18` | dead | nit | Re-exports only tests use. | **kept** |
| 38 | `ocd/trading.rs:512-517` | duplicated | nit | `/dev/urandom` hand-open. | **kept** |
| 39 | `oc-core/broker.rs:716-738` | defensive | nit | Missing spec counted as flat equity. | **kept** |
| 40 | `oc-core/broker.rs:711-714` | other | nit | Misplaced doc comment / stale header. | **kept** |

Counts by kind: money-bug 16, dead 8, duplicated 6, weak-test 4, defensive 3,
other 3 (40 findings). By severity: blocker 9, major 4, minor 22, nit 5.

## Deliberately kept

- Everything marked **kept**: the remaining weak tests are not deleted (70.3(c):
  a test is removed only when it tests code that was removed), and the guard
  contract used by tests stays until the owner decides the route table.
- Findings **open** are real and recorded; they were not silently dropped and
  belong to the same batch or to a follow-up step.

## Gate

Full gate output is in the step report; targeted tests run per commit.

## 70.16 review round (2026-12-17)

Reviewer: a read-only subagent that did not write the code, given the step
requirements and the commit `839e03c`; it did not see the author's notes.
Every major finding below was reproduced with a test before the fix.

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `ocd/paper.rs:173-195` | feature-inert | major | `feed_conversions` only reads quotes; nothing adds the converting pair to `Interest`, so GBPUSD is never streamed unless a tab watches it. | **fixed** `671e7bf`: `Interest::ensure_base` on every tick, one bump when new. |
| 2 | `oc-core/broker.rs:731,801` | money-bug | major | A missing conversion silently drops the position from `equity`, so the drawdown guard and free margin are blind to it. | **fixed** `671e7bf`: `Balance.unpriced` names the symbols; the card shows them; a new order is refused while the book is unpriced. |
| 3 | `oc-core/broker.rs:886` vs `:1575` | money-bug | major | The stop path closes at a zero P&L when the conversion is missing; the manual close refuses by name. | **fixed** `671e7bf`: the stop and a resting order wait while the pair has no rate. |
| 4 | `oc-core/broker.rs:1280` | money-bug | major | Working orders reserve no margin, so a ladder passes each rung alone. | **fixed** `671e7bf`: `margin_used_now` includes working orders at their price. |
| 5 | `oc-core/costs.rs:350` | money-bug | major | `quoted_in` guesses the quote currency from the ticker; `USOIL`/`NATGAS` have none. | **fixed** `671e7bf`: the venue's `quoteCurrency` is carried into the broker; the ticker stays the fallback only. |
| 6 | `oc-core/broker.rs:702` | defensive | minor | The direct conversion branch accepts a zero/crossed converter; only the inverse branch guards it. | **fixed** `671e7bf`. |
| 7 | `oc-core/broker.rs:1280` | money-bug | minor | A reducing netting order is charged margin as if it opened a new position. | **fixed** `671e7bf`: the opposite position's lots are netted first. |
| 8 | `ocd/tests/trading_routes.rs:720` | weak-test | minor | The modify test cannot fail if the route block is removed: the broker already has the spec from `place`. | **fixed** `671e7bf`: the stored spec and the live cell are dropped before the PATCH. |
| 9 | `ocd/trading_api.rs:679` vs `:425` | duplicated | minor | The spec/leverage/conversion block is copied between submit and modify. | **kept** — a two-call extraction would hide which route feeds what; recorded. |
| 10 | `ocd/trading_api.rs:631` | defensive | minor | `PatchBody` has no `deny_unknown_fields`; a typo answers `ok`. | **kept** — the broker refuses unsupported position fields; a body of only unknown fields is a no-op, not a money path. |
| 11 | `oc-core/broker.rs:670` | dead | minor | `currency()` has no caller. | **kept** — it is the account currency contract used by the lab card; removing it is a sweep edit. |
| 12 | `oc-core/broker.rs:55,676` | duplicated | minor | The pair names are built twice. | **kept** — the second copy is the inverse; recorded. |
| 13 | `oc-core/broker.rs:1250` | duplicated | minor | `check_spec` repeats `sizing::LotRules::check`. | **kept** — the messages differ on purpose (`symbol spec:` vs `invalid_spec`). |
| 14 | `oc-core/costs.rs:321` | duplicated | nit | Inline New York zone while `stepper::Anchor::CalendarDay` names it. | **kept** — the anchor's timezone helper is private. |
| 15 | `src/__tests__/lab-panel.test.tsx:206` | weak-test | minor | `"margin not modelled"` was never rendered. | **kept** — the branch is covered by the route test `leverage_is_per_account...`. |
| 16 | `src/pages/trading/LabPanel.tsx:446` | other | minor | The conversion feature line is static. | **partly fixed** `671e7bf`: unpriced symbols are named; the "live cross" wording stays. |
| 17 | `ocd/trading_api.rs:430,700` | defensive | minor | `set_leverage` is pushed from four places. | **kept** — cheap and defensive against a stale cell. |
| 18 | `ocd/paper.rs:361` | other | nit | `feed_conversions` runs before `set_time`. | **kept** — the converter tick's own time is the fill time. |
| 19 | roadmap 70.16 (2) | other | minor | cTrader margin reads the venue's number and does not gate an order. | **kept by decision**: the venue refuses, and a local gate would duplicate its rules. |

Counts by kind: money-bug 5, feature-inert 1, dead/duplicated/defensive/weak-test/other 13.
By severity: major 5, minor 12, nit 2.

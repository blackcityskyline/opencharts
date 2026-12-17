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
| 19 | `ocd/trading.rs:171-185` | defensive | minor | `user_id IS NULL` matches any user's token. | **open** |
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

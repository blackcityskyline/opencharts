# Sweep batch J — tests (70.13, by 70.3)

Reviewer: three independent read-only subagents that did not write the code:
combined (whole test tree), frontend (`src/**/__tests__/`) and Rust
(`server/crates/**/tests/` plus inline `#[cfg(test)]` modules). Each reviewed
for tests that cannot fail, duplicated fixtures, snapshot noise, tests of
removed behaviour and flaky timing/environment races. The named flaky tests
were made deterministic by fixing their cause, not by adding retries.

No production bug was found by this batch; all changes are tests or test
seams. Red/fix pairs are therefore absent (no red test preceded a production
fix); the named-flake commits below fix the test cause directly.

## Lines

| Batch scope | Before | After |
|---|---|---|
| Production (test seams and inline test modules, 7 files) | 10 576 | 10 671 (+95) |
| Tests (54 changed files) | 29 824 | 29 907 (+83) |
| Docs (2 changed files) | — | this file + roadmap tick |

Production covers the changed `server/crates/*/src/*.rs` files
(`backtest.rs`, `stats.rs`, `archive.rs`, `experiments.rs`,
`gateway_broker.rs`, `lib.rs`, `proxies.rs`); most of the delta is inline
test-module code plus the env-free `AppState`/proxy seeding seams. Tests cover
the changed files under `src/__tests__/`, `src/hyperliquid/__tests__/` and
`server/crates/*/tests/`. Docs: this file and the roadmap tick.

Commits:

| Commit | Purpose |
|---|---|
| `7beb17c` | unique scratch repo for the recorded-run rerun test |
| `3e2af10` | deterministic cancel progress hook for the in-run cancel test |
| `7ff8e83` | normal recovery timeout for the query-budget 503 test |
| `d25bdbd` | atomic script install for `ocd-cli pull` and backup roundtrip |
| `7b457c4` | exact SDK limit and refusal assertions |
| `9d0c364` | honour `OC_LIVE_TESTS` in the opt-in Binance suite |
| `227334b` | run `check-generated` against a temporary tree |
| `3651ce7` | shared SDK fixture, stale assertion and listener cleanup |
| `7c95e5c` | pin setup responses, real candle invariants, stale comment |
| `3e7c98c` | env-free test seams; convert six Rust suites away from process env |
| `9a7db6a` | event fences instead of silence windows; remove dead test seams |
| `09a7970` | frontend sleeps to deterministic fences; tighten weak assertions |
| `933156b` | `refactor: sweep batch J` — share the Binance test `FakeSocket` |
| `4bc4121` | gate follow-up: name the backtest tuple types for clippy; move the `node:fs` type directive for tsc |
| `12fb7cf` | gate follow-up: assert the query-timeout message text exactly instead of looking for `50` |

Cleanup commit `933156b refactor: sweep batch J`:

| Cleanup file | Before | After |
|---|---|---|
| `src/__tests__/binance-adapter.test.ts` | 193 | 161 |

The cleanup removes three inline `FakeSocket` classes in favour of one local
test helper with the same interface. The 20-file frontend cleanup `09a7970`
net changes tests by +66 lines (140 insertions, 74 deletions).

## Removed or rewritten assertions / tests

- Removed `pane-layout.test.ts` — “has no pane resize for the value axis: that
  gesture zooms the scale”: asserted removed exports (`splitPaneStretch`,
  `MIN_INDICATOR_PANE_HEIGHT`).
- Removed `replay-follow.test.ts` — duplicate span assertion
  `expect(range!.to - range!.from).toBe(50)`; the exact `{ from, to }` equality
  in the same test already pins it.
- Removed `ocd-session-cleanup.test.ts` — tautology
  `expect(clearUserLocalData).toBeTypeOf("function")` and its unused import.
- Removed `sdk-timeframes.test.ts` — unused duplicate `htfs` calculation.
- Removed `components.test.tsx` — private-shape pin `typeof order._submit`.
- Removed `sdk-indicator.test.tsx` — private-shape pin
  `typeof primitive.setDrawings`.
- Rewrote `indicator-sandbox-source.test.tsx` OR smoke check into per-seed
  expectations: `TT_FRACTALS` produces markers only; every other seed produces
  plotted points.
- Rewrote `indicator-render.test.tsx` marker checks: every overlay marker has
  a finite time, valid position and arrow shape; the pane indicator must place
  non-empty markers on its own series and leave the candle-series marker
  plugin empty.
- Rewrote `features.test.ts` no-session transport check to assert no
  `ReplayStateChanged` event is broadcast, not merely that calls do not throw.
- Rewrote `compliance.test.tsx` fail-closed/fail-open checks to also assert
  the app/region page is absent; `security.test.tsx` now exercises both
  allowed and unscreened passthrough for place and modify.
- Rewrote `news-overlay.test.tsx` waiting for a bubble flag element instead of
  counting any `<div>` in the container.
- Rewrote `sdk-runtime.test.ts` weak timing/empty-log checks into exact limit
  errors, kept pre-throw plot/log work; `strategy-api.test.ts` now pins exact
  MFE/MAE, modify refusal event, budget error and cursor, and the compile
  error for an unknown timeframe.
- Replaced swallowed `.catch(() => undefined)` in
  `review.marketData.test.ts`, `trading.test.ts`, `trading.review.test.ts` and
  `walletReview.test.ts` with exact resolved/refused assertions.
- Replaced fixed sleeps in `indicator-write-race.test.tsx` (kv echo GET fence),
  `trade-detail-drawer.test.tsx`, `chart-grid.test.tsx` (one animation frame),
  `chart-switch.test.tsx` and `batch-h-store-lifecycle.test.ts` (0 ms/timer
  flushes), `ocd-market-data.test.ts` (wait for socket open),
  `walletReview.test.ts` (explicit deferred gate), and tightened explicit
  timeouts to the suite default or small values.
- Replaced count-only `lab-panel.test.tsx` assertions with named list/table
  rows, text and chart-point assertions.
- Rust: replaced `let _ = call(...)` discards with status/body assertions in
  `accounts.rs`, `archive.rs`, `costs.rs`, `mcp.rs`, `scripts.rs`; removed
  tautological candle invariant `< high.min(open)` and `volume >= 0` in
  `ctrader.rs`; removed unused `intent` binding; removed dead `FakeGateway`
  controls and `#![allow(dead_code)]`; fixed stale retention comment in
  `pull.rs`; replaced WS/USER silence windows with ordered `ServerEvent::Kv`
  fences; widened load-sensitive thresholds with documented ceilings.

## Bug and flake fixes

| Cause | Commit |
|---|---|
| `backtest::tests::a_recorded_run_reruns` reused a PID-only scratch path that parallel tests could collide on. | `7beb17c` |
| `backtest::tests::a_cancel_lands` raced a watcher thread against a fast run. Now paused at the first progress tick, then cancelled and released. | `3e2af10` |
| `stats::tests::the_budget_answers_503` reused a 50 ms timeout on the recovery query under load. Recovery gets a normal 5 s budget; error code/status/message pinned. | `7ff8e83` |
| `ocd-cli pull` ETXTBSY: fake scripts were written in place before concurrent forks exec'd them. Scripts are staged and renamed atomically (`pull.rs`, `backup_roundtrip.rs`). | `d25bdbd` |
| Parallel Rust suites mutated process-wide `OCD_DATA_DIR`, `OCD_LAB_DIR`, `OCD_GATEWAY_PLAIN_NETS`, `ALL_PROXY`/`NO_PROXY`. Added `AppState::{with_data_dir,with_lab_dir,with_gateway_plain_nets}` and `proxies::seed_from_values`; converted six suites. | `3e7c98c` |
| Timing fences in `ws.rs`, `concurrency.rs`, `archive.rs`, `gateway_broker.rs`; dead test seams in `fake_gateway.rs` and unused bindings removed. | `9a7db6a` |
| Weak/discarded Rust assertions and stale comment fixed. | `7c95e5c` |
| Frontend fixed sleeps and weak assertions replaced. | `09a7970` |
| Duplicated Binance socket test helper. | `933156b` |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `server/crates/ocd/src/backtest.rs:1389-1410` | flaky | major | Named rerun test reused a PID-only scratch path; parallel runs collided. | **fixed** `7beb17c` |
| 2 | `server/crates/ocd/src/backtest.rs:1058-1130` | flaky | major | Named cancel test raced a watcher thread against a fast run. | **fixed** `3e2af10` |
| 3 | `server/crates/ocd/src/stats.rs:679-699` | flaky | major | Named 503 test recovery query inherited the 50 ms timeout and failed under load. | **fixed** `7ff8e83` |
| 4 | `server/crates/ocd-cli/tests/pull.rs:39-48`, `server/crates/ocd/tests/backup_roundtrip.rs:42-55` | flaky | major | Fake executable scripts were written in place, causing ETXTBSY on concurrent forks. | **fixed** `d25bdbd` |
| 5 | `server/crates/ocd/tests/{backup,captures,gateway,journal_export,user_isolation,net}.rs` | race | major | Tests mutated process environment in parallel. | **fixed** `3e7c98c` |
| 6 | `server/crates/ocd/tests/{backup,backup_roundtrip,mcp,mcp_conformance,lab_isolation,journal_attachments}.rs` | race | minor | Remaining env mutations are for CLI/settings paths or unique temp roots; no parallel default reads depend on them. | **kept** — needs more seams/process isolation |
| 7 | `server/crates/ocd/tests/ws.rs:388-458` | timing | major | Fixed silence windows could pass/fail by scheduling. | **fixed** `9a7db6a` ordered kv fences |
| 8 | `server/crates/ocd/tests/concurrency.rs:97-112` | timing | minor | Sub-200 ms load-sensitive thresholds. | **fixed** `9a7db6a` 2 s ceiling |
| 9 | `server/crates/ocd/src/archive.rs:2234-2242` | timing | minor | Live-call threshold 100 ms left too little scheduler margin. | **fixed** `9a7db6a` 180 ms |
| 10 | `server/crates/ocd/src/gateway_broker.rs:2230-2250` | timing | minor | Writer-lock holder lasted 400 ms while the assertion allowed 250 ms. | **fixed** `9a7db6a` |
| 11 | `server/crates/ocd/tests/{ctrader,agent_trading,journal_attachments,route_admission}.rs` | dead | minor | Discarded `let _ = intent/result` bindings hid failures; unused `intent` binding. | **fixed** `9a7db6a` |
| 12 | `server/crates/ocd/tests/support/fake_gateway.rs:8-770` | dead | minor | Dead `Drop`/refuse/close test controls and blanket `dead_code` allow. | **fixed** `9a7db6a` |
| 13 | `server/crates/ocd/tests/{accounts,archive,costs,mcp,scripts}.rs` | weak-test | major | `let _ = call(...)` discarded setup/delete/retry responses. | **fixed** `7c95e5c` |
| 14 | `server/crates/ocd/tests/ctrader.rs:2102-2112,3227-3240` | weak-test | minor | Tautological high bound and `volume >= 0`; refused retry result discarded. | **fixed** `7c95e5c` |
| 15 | `server/crates/ocd/src/stats.rs:679-690` | weak-test | minor | 503 test checked only error code, not HTTP status or message. | **fixed** `7c95e5c` |
| 16 | `server/crates/ocd-cli/tests/pull.rs:250-254` | stale-test | nit | Retention comment described four months while fixture has eight. | **fixed** `7c95e5c` |
| 17 | `src/__tests__/sdk-runtime.test.ts:107-195` | weak-test | major | Limit tests used wall-clock bounds; throw test expected empty logs despite pre-throw work. | **fixed** `7b457c4` |
| 18 | `src/__tests__/strategy-api.test.ts:215-896` | weak-test | major | MFE/MAE only checked signs; modify refusal/budget/timeframe outcomes too loose. | **fixed** `7b457c4` |
| 19 | `src/__tests__/binance-live.test.ts:12-16` | hygiene | minor | Live suite ignored `OC_LIVE_TESTS` from the environment. | **fixed** `9d0c364` |
| 20 | `src/__tests__/check-generated.test.ts:27-70` | hygiene | major | Mutated the repository fixture while testing it and restored mtime in a finally. | **fixed** `227334b` temp tree |
| 21 | `src/__tests__/sdk-{alerts,examples,host,timeframes}.test.ts` | duplicated | minor | Each test remapped the SDK fixture to candles. | **fixed** `3651ce7` shared `sdkBars` |
| 22 | `src/__tests__/pane-layout.test.ts:35-42` | stale-test | minor | Test asserted removed exports are absent. | **fixed** `3651ce7` removed |
| 23 | `src/__tests__/replay-follow.test.ts:16-20` | duplicated | nit | Redundant span assertion after exact range equality. | **fixed** `3651ce7` removed |
| 24 | `src/__tests__/report-overlay.test.ts:15-46` | resource | minor | Listeners leaked if an assertion failed. | **fixed** `3651ce7` try/finally |
| 25 | `src/hyperliquid/__tests__/symbols.test.ts:38-50` | flaky | minor | Unseeded `Math.random` property test. | **fixed** `3651ce7` seeded |
| 26 | `src/__tests__/sdk-alerts.test.ts` etc. | duplicated | nit | Duplicate fixture imports/mappers. | **fixed** `3651ce7` |
| 27 | `src/__tests__/sdk-timeframes.test.ts:46-56` | dead | nit | Unused duplicate `htfs` computation kept alive by `void htfs`. | **fixed** `3651ce7` |
| 28 | `src/__tests__/{indicator-write-race,trade-detail-drawer,chart-grid,chart-switch,batch-h-store-lifecycle,ocd-market-data}.test.ts*` | flaky | major | Fixed sleeps/timeouts as synchronization. | **fixed** `09a7970` event frames |
| 29 | `src/hyperliquid/__tests__/walletReview.test.ts:291` | flaky | minor | 20 ms sleep held a concurrency window. | **fixed** `09a7970` deferred gate |
| 30 | `src/__tests__/lab-panel.test.tsx:175-265` | weak-test | minor | Count-only text/polyline assertions passed on any match. | **fixed** `09a7970` named elements/points |
| 31 | `src/__tests__/ocd-session-cleanup.test.ts:39` | weak-test | nit | Tautological type assertion on an imported function. | **fixed** `09a7970` |
| 32 | `src/hyperliquid/__tests__/{review.marketData,trading,trading.review,walletReview}.test.ts` | weak-test | major | `.catch(() => undefined)` swallowed rejected/valid outcomes. | **fixed** `09a7970` |
| 33 | `src/__tests__/indicator-sandbox-source.test.tsx:36` | weak-test | minor | OR smoke assertion passed if either plots or markers existed. | **fixed** `09a7970` |
| 34 | `src/__tests__/indicator-render.test.tsx:195-218` | weak-test | minor | Marker tests checked only the first shape or that setMarkers was called. | **fixed** `09a7970` |
| 35 | `src/__tests__/features.test.ts:180-186` | weak-test | minor | No-session test only asserted not throwing. | **fixed** `09a7970` asserts no events |
| 36 | `src/hyperliquid/__tests__/compliance.test.tsx:278-299`, `security.test.tsx:123-142` | weak-test | minor | Fail-closed/open checks omitted app absence; guard passthrough tested only unscreened. | **fixed** `09a7970` |
| 37 | `src/__tests__/components.test.tsx:118` | brittle | minor | Private-shape pin on `order._submit`. | **fixed** `09a7970` removed |
| 38 | `src/__tests__/sdk-indicator.test.tsx:265` | brittle | minor | Private-shape pin on `primitive.setDrawings`. | **fixed** `09a7970` removed |
| 39 | `src/__tests__/news-overlay.test.tsx:67` | weak-test | minor | Waited for any `<div>` instead of the marker element. | **fixed** `09a7970` |
| 40 | `src/__tests__/binance-adapter.test.ts:112-179` | duplicated | minor | Three inline `FakeSocket` classes with diverging fields. | **fixed** `933156b` |
| 41 | `src/__tests__/{indicator-render,sdk-indicator}.test.tsx:31-132` | duplicated | minor | Near-identical `fakeChart` mocks with different attachPrimitive/height needs. | **kept** — helper would need a narrow superset; per-suite isolation is clearer |
| 42 | `src/hyperliquid/__tests__/{trading,trading.review,ui.orderPanel,review.ui,marketData,wallet,walletReview}.test.*` | duplicated | minor | Repeated Hyperliquid market/env fixture setup. | **kept** — suites differ in mocked modules; shared fixture would couple them |
| 43 | `src/sdk/__golden__/*.json` (428 KB) | snapshot | minor | Large full-output golden files. | **kept** — 30.7 oracle-reviewed golden contract; oracle tests alongside pin semantics |
| 44 | `src/__tests__/deploy-guards.test.ts:14-20` | brittle | nit | Reads workflows from `process.cwd()` and pins text. | **kept** — header notes the defect was the line; vitest always runs repo root |
| 45 | `src/__tests__/{sdk-outputs,sdk-runtime}.test.ts:4-14` | duplicated | nit | Similar synthetic candle helper with different price shapes. | **kept** — values differ intentionally; sharing would obscure test intent |
| 46 | `src/hyperliquid/__tests__/{marketHours,review.math}.test.ts` | duplicated | nit | Overlapping market-hours boundary cases. | **kept** — each tests a different public helper; overlap is small |
| 47 | `src/__tests__/ocd-{storage,market-data,venues,push,trading-ui}.test.*` | duplicated | minor | Repeated OCD fetch/stub helpers. | **kept** — different fake APIs; deferred |
| 48 | `src/__tests__/{sizing,stepper}.test.ts` | duplicated | minor | Duplicate fixture-note validator. | **kept** — short local assertion; no shared test util yet |
| 49 | `server/crates/ocd/tests/{auth,trading_routes,settings,api_tokens}.rs` | duplicated | minor | Repeated integration HTTP helpers. | **kept** — each file has small local helpers; extracting a test crate is out of batch |
| 50 | `server/crates/ocd/tests/{mcp,mcp_conformance}.rs` | duplicated | minor | Similar fake source/bar setup. | **kept** — separate endpoints/scopes; duplication is contained |
| 51 | `server/crates/ocd/tests/{sources,liveness,streams}.rs`, `server/crates/ocd/src/pricing.rs:1252,1487-1495` | timing | minor | Bounded sleeps remain for network/socket readiness paths. | **kept** — waits are bounded and test real async transports; no deterministic fence available |
| 52 | `server/crates/ocd/src/backtest.rs:1173` | dead | nit | Ignored benchmark test. | **kept** — intentional timing benchmark, not a unit test |
| 53 | `src/__tests__/{journal-import-dialog,ocd-trading-ui}.test.*`, `src/hyperliquid/__tests__/trading.review.test.ts:282` | timing | minor | Small fixed flushes (10–30 ms) remain around async UI/REST settling. | **kept** — short flushes; conversion needs extra fake hooks; not in named flake list |

Counts by primary kind: flaky 7 (all fixed), race 2 (1 fixed, 1 kept), timing 6
(4 fixed, 2 kept), dead 4 (3 fixed, 1 kept), weak-test 13 (all fixed),
duplicated 12 (4 fixed, 8 kept), stale-test 2 (both fixed), hygiene 2 (both
fixed), resource 1 (fixed), brittle 3 (2 fixed, 1 kept), snapshot 1 (kept).
Severity: major 12 (all fixed), minor 32 (22 fixed, 10 kept), nit 9 (5 fixed,
4 kept). All major findings were fixed; no money, security or foreign-data
blocker was found in tests.

## Deliberately kept / open

- Remaining process-env mutations in Rust integration suites are recorded in
  row 6; converting them needs more seams or a child process.
- Duplicated fixtures/helpers in rows 41–50 are local and readable; merging
  them would create a test-utils module with cross-suite coupling.
- Golden snapshots are deliberate per 30.7; the oracle tests alongside them
  pin the maths independently.
- Bounded transport timing checks in row 51 remain because a real socket/HTTP
  path is under test; no deterministic event exists to fence them.

## Budget

Batch J sweeps the whole test tree, far above the 1 500-line production budget
(production files only carry test seams/inline test modules: +90 lines). Test
files net +83 lines after cleanup; the diff is 519 insertions / 346 deletions.
Splitting the test tree would break the roadmap's batch boundary.

## Gate

Full gate runs after the docs tick; results are in the step report.

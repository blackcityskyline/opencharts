# Sweep batch E — backtest and research (70.8, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a); it did not see the author's notes.
Findings were re-checked against the source; every fixed bug got a failing
test in its own commit before the fix. `oc-core/src/strategy.rs` does not exist
in this tree, so the batch covers the eight files actually present.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 5 110 | 1 986 |
| after | 5 248 (+138) | 2 378 (+392) |

Production counts every line before the first `#[cfg(test)]` across
`ocd/src/{backtest,experiments,robustness,stats,stats_registry,pricing}.rs`
and `oc-core/src/{stats,indicators}.rs`. Separate test-file additions (not in
the module count): `ocd/tests/user_isolation.rs` +106 (one test). Docs: this
file, 87 lines, plus the roadmap tick.

Commits: red tests and fixes below; cleanup `1b4a8c0 refactor: sweep batch E`
(removed the no-op `Params::for_indicator` pass-through and formatted the
batch).

## Bug fixes (each its own red test first, own commit)

| Red test | Fix | Bug |
|---|---|---|
| `5f255d5` | `264ac05` | Sweep, holdout, Monte Carlo and rerun jobs were submitted without the acting user id; `rerun` also cancelled without an owner check. All reach the job service with the caller and `cancel` is scoped. Test `sweep_holdout_and_rerun_jobs_belong_to_the_caller`. |
| `63459ef` | `1e1f784` | The 32-job queue cap counted finished jobs kept for their reports, so 32 completed runs refused every new job. Capacity now counts only active queued/running jobs, under the same lock that chooses the id and pushes. The finish path clears the last request/config; retention keeps `KEEP=50`. |
| `9c005ef` | `e20e03e` | The shared indicator cache was keyed by the literal `id:close` instead of the submitted steps' bars: a second job with different bars got the first job's series. The key now includes a SHA-256 hash of the bars. Test `a_requested_indicator_comes_from_the_accelerator_and_the_cache` asserts a recompute for different bars. |
| `1e04a34` | `42d63f8` | The sweep memory precheck counted only the serialised config JSON, not the per-step and source estimate `submit` applies, so a sweep could pass the precheck and then fail half-way. The precheck now sums `steps * BYTES_PER_STEP + source + plan` against one cap. |
| `a983f8a` | `1197150` | Backtest journal import accepted any account name (including another user's or none), hashed trade ids without user or account (cross-account collision), and trusted missing/non-finite `tickSize`/`contractSize` or prices whose tick count overflowed `i64`. Import now requires an existing owned account, includes `user_id` and account in the id hash, refuses unusable spec fields, and skips unfittable prices. Existing import test seeds the account. |
| `b0d42e6` | `ce32413` | `local_midnight`'s DST fallback interpreted a naive post-gap time as UTC, shifting the window by the zone offset. It now scans local minutes until the zone resolves, covering one-hour, half-hour and skipped-day transitions. |
| `2868031` | `23734ff` | The cell cap used `(CELL_CAP / columns).max(1)`, so more aggregates + `with_days` than `CELL_CAP` still emitted one group with 10 004 cells. `cap` is now zero when columns do not fit; groups are truncated before aggregation. |
| `356867a` | `cdee8ed` | `stats/query` and `stats/range` accepted a century-wide span and synchronously walked every local date in `windows`/`skipped_hours` before reading. Both now reject spans over 3 660 days with a 400. |
| `f6d822b` | `8a982eb` | `stats_registry` used `(? IS NULL OR user_id = ?)` as a wildcard when `user_id` was `None`, listing every user's metrics and saved queries and allowing overwrite/delete by name. Reads now return empty without a user, mutations return 403, and every query binds an explicit user. |
| `0857828` | `418e59a` | `parse_line` accepted `NaN`, infinity, zero and crossed bid/ask ticks; the stream now drops them. The same fix bounds `read_lines` at 64 KiB without a newline. |
| `80b3ae1` | `1e1427d` | The process-wide indicator cache could grow without bound across jobs. It is capped at 32 entries with oldest-key eviction; recompute-after-insert duplicates are collapsed under the lock. |
| (no new test) | `fe3ad1d` | Up to 10 000 Monte Carlo rounds for a large trade list ran inline on an async worker; `spawn_blocking` moves the same pure calculation off the runtime. Covered by existing `monte_carlo_is_reproducible_with_its_seed`. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `ocd/robustness.rs` sweep/holdout, `backtest.rs` submit/cancel, `experiments.rs` rerun | security | blocker | Jobs were not stamped with the acting user and rerun cancellation was not scoped, exposing another user's runs and results. | **fixed** `264ac05` |
| 2 | `ocd/backtest.rs:310` | resource | blocker | Finished jobs counted against the 32-job queue, permanently refusing new jobs after 32 runs. | **fixed** `1e1f784` |
| 3 | `ocd/backtest.rs:560` | data-bug | blocker | Indicator cache key `id:close` returned a previous job's bars whenever the steps differed. | **fixed** `e20e03e` |
| 4 | `ocd/experiments.rs:672-790` | security/data-bug | blocker | Backtest journal import trusted account ownership, trade-id uniqueness, tick/contract spec and integer overflow. | **fixed** `1197150` |
| 5 | `ocd/robustness.rs:176-200` | resource | major | Sweep memory check ignored per-step and source bytes. | **fixed** `42d63f8` |
| 6 | `oc-core/stats.rs:458-477` | data-bug | major | DST-skipped midnight window started at the wrong UTC instant. | **fixed** `ce32413` |
| 7 | `oc-core/stats.rs:684-730` | resource/other | major | Cell cap could be exceeded when columns alone exceeded 10 000. | **fixed** `23734ff` |
| 8 | `ocd/stats.rs:295,398` | resource | major | Unbounded date span held a worker walking local days. | **fixed** `cdee8ed` |
| 9 | `ocd/stats_registry.rs:59-140,300-440` | security | major | `None` user wildcard exposed and allowed overwriting all users' registry rows. | **fixed** `8a982eb` |
| 10 | `ocd/pricing.rs:read_lines` | resource | major | Unbounded line read could grow memory forever on a stream without newlines. | **fixed** `418e59a` |
| 11 | `ocd/pricing.rs:parse_line` | data-bug | major | Non-finite, zero and crossed quotes became ticks. | **fixed** `418e59a` |
| 12 | `ocd/backtest.rs:IndicatorCache` | resource | major | Shared indicator cache had no size bound. | **fixed** `1e1427d` |
| 13 | `ocd/robustness.rs:351-373` | resource | major | Monte Carlo shuffles blocked the async worker. | **fixed** `fe3ad1d` |
| 14 | `oc-core/stats.rs:624-635` | data-bug | major | `true_range` for the first bar of a fetched/filtered window uses high−low instead of the previous chronological close across window gaps; fixing needs archive context reads and de-duplication. | **open** — recorded; not a money/security blocker. |
| 15 | `ocd/experiments.rs:508-610` | security | minor | Lab run list/get/report/rerun/strategy are one shared store with no per-user filter; writes are owner-gated and the code notes per-user labs are future work. | **open** — batch F reviews the MCP read paths too; needs per-user lab storage. |
| 16 | `oc-core/indicators.rs:58-77` | duplicated | nit | `Params::for_indicator` returned every field unchanged. | **fixed** `1b4a8c0` (removed) |
| 17 | `ocd/backtest.rs` tests | weak-test | minor | Import tests did not cover foreign/missing accounts or non-finite spec; queue test did not check finished-job exhaustion; cache test did not check differing bars. | **fixed** by the red tests above. |
| 18 | `ocd/experiments.rs` tests | weak-test | minor | No test for spec-less or overflow import rows beyond the new fixture. | **kept** — new import test covers tick/contract/overflow; malformed run JSON is rejected by the same guards. |

Counts by kind: security 5 (4 fixed, 1 open), resource 6 (all fixed),
data-bug 5 (4 fixed, 1 open), duplicated 1 (fixed), weak-test 2 (1 fixed,
1 kept). By severity: blocker 4 (all fixed), major 10 (9 fixed, 1 open),
minor 3 (1 fixed, 1 open, 1 kept), nit 1 (fixed).

## Deliberately kept / open

- `true_range` at a filtered-window boundary is real but non-blocking; the fix
  needs previous-bar context from the archive without duplicating bars.
- The shared lab store is owner-write only; per-user reads belong with the
  later accounts/lab split.

## Budget

Batch E is 5 248 production lines against the 1 500-line budget: the step
names eight modules across two crates, including the whole backtest runner,
experiments store, robustness routes, stats routes/engine, registry and
pricing stream. No smaller split matches the roadmap's batch boundary.

## Gate

Targeted tests ran per commit; full workspace gate is in the step report.

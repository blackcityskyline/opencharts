# Sweep batch C — data feeds (70.6, by 70.3)

Reviewer: a read-only subagent that did not write the code, given the module
list and the five questions of 70.3(a); it did not see the author's notes.
Every reported blocker was re-checked against the source before a test was
written.

## Lines

| Batch files | Production | Tests |
|---|---|---|
| before | 8 918 | 3 308 |
| after | 8 887 (-31) | 3 325 (+17) |

Production counts every line before the first `#[cfg(test)]` across
`oanda.rs`, `binance.rs`, `bybit.rs`, `ctrader.rs`, `market.rs`, `candles.rs`,
`source.rs`, `sources.rs`, `net.rs`, `proxies.rs`, `liveness.rs`, `calendar.rs`,
`archive.rs`. The external tests of the batch (`tests/{oanda,ctrader,market,`
`candles,sources,net,proxies,calendar,archive,streams,liveness,venue_contracts}.rs`)
are 8 043 lines before and after: the fixes added one unit test, no integration
file changed.

Git counts `sources.rs` at 1 458 production lines and `proxies.rs` at 1 198;
`archive.rs` is 657 production and 1 901 test lines.

Commits: `2dc7f90 fix(ocd): never trade an account the token cannot see`;
`be46aa1 refactor: sweep batch C`.

## Bug fixes (each its own red test first, own commit)

1. **`ctrader.rs:1723` `pick_account`, money/high.** A configured
   `credentials.account_id` missing from the token's account list fell through
   to the login match and then to `accounts.first()`, so orders could land on a
   different account than the secret names; the login path refuses the same
   miss by name. Red test
   `a_configured_account_the_token_cannot_see_is_refused`; the fix returns
   `Error::NoAccount(id)` and never falls through.

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `ocd/ctrader.rs:1723` | money-bug | major | A configured account absent from the list silently falls through to another account. | **fixed** `2dc7f90` |
| 2 | `ocd/oanda.rs:47` | dead | minor | `accepted_timeframes()` has no caller (`timeframe_ids()` is the one used). | **fixed** `be46aa1` |
| 3 | `ocd/oanda.rs:616` | dead | minor | `OandaClient::symbols()` has no caller. | **fixed** `be46aa1` |
| 4 | `ocd/binance.rs:319` | dead | minor | `BinanceClient::symbols()` has no caller. | **fixed** `be46aa1` |
| 5 | `ocd/bybit.rs:371` | dead | minor | `BybitClient::symbols()` has no caller. | **fixed** `be46aa1` |
| 6 | `ocd/ctrader.rs:1539` | dead | minor | `Session::symbol_by_id` has no caller. | **fixed** `be46aa1` |
| 7 | `ocd/ctrader.rs:350` | dead | minor | `Credentials::symbols_from_lookup` has no caller. | **fixed** `be46aa1` |
| 8 | `ocd/ctrader.rs:456` | dead (test-only) | minor | `Error::is_rate_limited` is used only by the venue contract test. | **kept** — it is the contract's own assertion; deleting it would delete behaviour coverage. |
| 9 | `ocd/ctrader.rs:369` | dead (test-only) | minor | `Credentials::refresh_due` is used only by its unit test. | **kept** — the 80 % refresh rule is production code called from the session; the unit test pins it. |
| 10 | `ocd/ctrader.rs:1633` | dead (test-only) | minor | `Session::heartbeat` is driven only by `tests/ctrader.rs`. | **kept** — the 66.3 liveness seam. |
| 11 | `ocd/binance.rs:222` / `bybit.rs:245` | duplicated | minor | `number()` is byte-identical in both venues. | **kept** — six lines; a shared home couples two unrelated venue modules to save 6. |
| 12 | `ocd/binance.rs:140` / `bybit.rs:112` | duplicated | minor | `decimals()` is byte-identical. | **kept** — same reason; both are `pub` and used only inside their module. |
| 13 | `ocd/oanda.rs:134` / `binance.rs:190` / `bybit.rs:206` / `ctrader.rs:904,925` | duplicated | minor | Four tick-size idioms; all equal for n = 0…8 (checked), so not a bug. | **kept** — merging forces one venue to adopt another's error handling. |
| 14 | `ocd/ctrader.rs:553-565` / `652-664` | duplicated | minor | The `ERROR`/`ERROR_PLATFORM` mapping is written twice. | **kept** — the two call sites build different futures; a closure would be longer. |
| 15 | `ocd/oanda.rs:267` / `ctrader.rs:930` | duplicated | minor | Two name→category heuristics with different rules. | **kept** — they encode different venue universes; they are not the same rule. |
| 16 | `ocd/oanda.rs:51` / `ctrader.rs:738` / `source.rs:96` | duplicated | minor | Symbol normalisation is re-invented; `VenueSymbol::canonical` exists. | **kept** — the venue clients normalise their own native ids before the lookup, which `canonical` does not cover. |
| 17 | `ocd/candles.rs:92,137` + 3 | duplicated | minor | `limit.unwrap_or(500)` in five places. | **kept** — the default belongs to each venue's own page cap; one constant would hide that. |
| 18 | `ocd/oanda.rs:542,547` + 2 | duplicated | minor | `Route::direct()` built twice per client. | **kept** — no behaviour; a field would be a refactor with no finding behind it. |
| 19 | `ocd/sources.rs:833` | dead | minor | `let Some(declared) = … find(…)` result immediately discarded. | **fixed** `be46aa1`: `any()` test. |
| 20 | `ocd/sources.rs:670` | other | minor | The field-object doc is attached to `source_ids`. | **fixed** `be46aa1`: moved to `check_fields`. |
| 21 | `ocd/sources.rs:1236` | defensive | minor | `row.user_id.unwrap_or(0)` would save a token under user 0 on a NULL owner. | **fixed** `be46aa1`: a named failed probe. |
| 22 | `ocd/tests/bybit.rs:926` (in-file) | weak-test | minor | `assert_eq!(PING_EVERY, Duration::from_secs(20))` asserts the literal against itself. | **fixed** `be46aa1`: deleted; the ping is covered by `tests/streams.rs:384` through `with_ping_every`. |

Clean modules: `archive.rs` (657 production lines), `proxies.rs` (1 198),
`liveness.rs` (219), `calendar.rs` (748), `net.rs` (625), `market.rs` (196) —
no dead, duplicated, defensive, weak-test or money finding.

Counts by kind: dead 9 (6 fixed, 3 kept as contracts), duplicated 8 (all kept,
reasons above), defensive/other 3 (fixed), weak-test 1 (fixed), money-bug 1
(fixed). By severity: major 1, minor 20, nit 1.

## Budget

Batch C is 8 887 production lines against the 1 500-line budget: ~6× over.
Largest: `ctrader.rs` 1 835, `sources.rs` 1 458, `proxies.rs` 1 198,
`calendar.rs` 748, `oanda.rs` 660, `archive.rs` 657. Split candidates for a
later step, not this one: `ctrader.rs` (protocol / session / accounts / error
blocks) and `sources.rs` (CRUD vs probe/import); `archive.rs`'s 1 901 test
lines could move to `tests/` if the budget counts them.

# Crate boundaries in `ocd`

The inventory of 67.2. It answers one question per module: how many lines it is, what it
touches, and how much of it is pure — so the moves of 67.3 onwards can be planned in batches a
review can hold in one sitting.

## How the numbers were taken

- **lines** — the file, tests included.
- **prod** / **unit** — the file split at its last `#[cfg(test)]`: production, then the unit
  tests that live in it.
- **integ** — the lines of `server/crates/ocd/tests/<module>.rs`, when that file exists. A `0`
  there does not mean untested; the suite may cover it from a neighbouring file
  (`lab_api` is driven by `tests/lab.rs`, `trading_api` by `tests/trading.rs`).
- **touches** — `db` (`sqlx`, `SqlitePool`, a transaction), `net` (`axum`, `reqwest`,
  `hyper`, a socket), `clock` (`now_seconds`, `SystemTime`, `Instant`), `files`
  (`std::fs`, `tokio::fs`, `include_str!`).
- **pure** — lines inside functions that take neither `AppState` nor a pool and mention none
  of the tokens above. This is the part a move to a pure crate would carry. It is a lower
  bound: a function that takes a plain struct built by its caller is pure here even when the
  caller is not, and a module can be mostly pure while its file is large.

The whole tree is 41 272 lines, of which 11 926 are pure by that measure. A move is planned by
**pure lines**, because that is what actually travels; the production lines stay behind as the
thin handler.

## The table

| module | lines | prod | unit | integ | pure | touches |
|---|--:|--:|--:|--:|--:|---|

| `accounts` | 1300 | 1300 | 0 | 721 | 179 | db, net, clock, files |
| `agent_trade` | 1051 | 1028 | 24 | 0 | 48 | db, net, clock |
| `agents` | 290 | 278 | 13 | 0 | 4 | db, net, clock |
| `alerts` | 542 | 429 | 114 | 402 | 68 | db, net, clock |
| `api_tokens` | 838 | 805 | 34 | 767 | 102 | db, net, clock, files |
| `archive` | 2400 | 1661 | 740 | 511 | 278 | db, net, clock |
| `audit` | 177 | 144 | 34 | 270 | 21 | db, net, clock |
| `auth` | 569 | 512 | 58 | 382 | 232 | db, net, clock, files |
| `backtest` | 1357 | 846 | 512 | 0 | 336 | net, clock, files |
| `backup` | 487 | 487 | 0 | 349 | 102 | db, net, clock, files |
| `binance` | 762 | 567 | 196 | 0 | 384 | net, clock |
| `broker` | 122 | 62 | 61 | 0 | 0 | db, clock |
| `bybit` | 943 | 725 | 219 | 0 | 488 | net, clock |
| `calendar` | 749 | 749 | 0 | 400 | 191 | db, net, clock |
| `candles` | 432 | 346 | 87 | 78 | 82 | db, clock |
| `capabilities` | 995 | 890 | 106 | 0 | 812 | none |
| `captures` | 340 | 340 | 0 | 373 | 34 | db, clock |
| `config` | 218 | 118 | 101 | 0 | 60 | none |
| `costs` | 1383 | 1383 | 0 | 544 | 382 | db, net, clock |
| `ctrader` | 1549 | 1505 | 45 | 1493 | 1005 | net, clock |
| `db` | 78 | 78 | 0 | 0 | 18 | db |
| `experiments` | 929 | 735 | 195 | 0 | 316 | db, net, clock |
| `fixture` | 286 | 231 | 56 | 0 | 113 | clock |
| `journal` | 1394 | 1280 | 115 | 551 | 303 | db, clock |
| `journal_api` | 904 | 904 | 0 | 0 | 117 | db, net, clock |
| `journal_attachments` | 489 | 489 | 0 | 323 | 45 | db, net, clock, files |
| `journal_export` | 572 | 482 | 91 | 287 | 221 | db, net, clock, files |
| `journal_import` | 603 | 557 | 47 | 331 | 119 | db, net, clock |
| `kv` | 285 | 285 | 0 | 366 | 40 | db, net, clock |
| `lab` | 284 | 284 | 0 | 1741 | 186 | db, net, clock |
| `lab_api` | 325 | 325 | 0 | 0 | 0 | db, net, clock |
| `lib` | 806 | 746 | 61 | 0 | 324 | db, net, clock |
| `liveness` | 272 | 216 | 57 | 192 | 15 | db, net, clock |
| `main` | 217 | 217 | 0 | 0 | 51 | db, net, clock, files |
| `manager` | 288 | 271 | 18 | 0 | 64 | db, clock |
| `market` | 197 | 197 | 0 | 642 | 37 | net, clock |
| `mcp` | 1737 | 1642 | 96 | 1496 | 545 | db, net, clock, files |
| `mcp_prompts` | 405 | 307 | 99 | 0 | 263 | none |
| `mcp_resources` | 916 | 847 | 70 | 0 | 235 | db, net, clock |
| `net` | 693 | 622 | 72 | 479 | 168 | db, net |
| `notifier` | 589 | 503 | 87 | 444 | 162 | db, net, clock |
| `oanda` | 663 | 628 | 36 | 358 | 389 | net |
| `oauth` | 371 | 371 | 0 | 463 | 75 | db, net, clock, files |
| `openapi` | 1651 | 1535 | 117 | 45 | 1364 | net |
| `paper` | 405 | 352 | 54 | 0 | 31 | db, net, clock |
| `pricing` | 1503 | 994 | 510 | 0 | 534 | db, net, clock |
| `proxies` | 1168 | 1168 | 0 | 753 | 141 | db, net, clock |
| `robustness` | 449 | 358 | 92 | 0 | 129 | net |
| `secrets` | 256 | 193 | 64 | 208 | 25 | db, clock, files |
| `sessions` | 74 | 27 | 48 | 0 | 0 | db |
| `source` | 227 | 194 | 34 | 0 | 167 | none |
| `sources` | 1419 | 1419 | 0 | 1027 | 250 | db, net, clock, files |
| `stats` | 660 | 607 | 54 | 369 | 111 | db, net, clock |
| `stats_registry` | 446 | 410 | 37 | 0 | 24 | db, net, clock |
| `trading` | 473 | 473 | 0 | 439 | 58 | db, net, clock, files |
| `trading_api` | 900 | 900 | 0 | 0 | 70 | db, net, clock |
| `ui_bridge` | 409 | 409 | 0 | 634 | 110 | db, net, clock |
| `webpush` | 331 | 294 | 38 | 0 | 33 | db, net, clock |
| `wiring` | 572 | 522 | 51 | 0 | 142 | db |
| `ws` | 522 | 446 | 77 | 676 | 123 | net, clock |
| **total** | **41272** | | | | **11926** | |

## The order of moves

The rule of the step: smallest pure modules with the most tests first, because a move that
carries its tests is checked in the same diff and a move of 20 lines can be reviewed in
minutes. Ranked by that rule, the head of the queue is:

| order | module | pure | tests it brings (unit + integ) |
|--:|---|--:|--:|

| 1 | `agents` | 4 | 13 + 0 |
| 2 | `liveness` | 15 | 57 + 192 |
| 3 | `db` | 18 | 0 + 0 |
| 4 | `audit` | 21 | 34 + 270 |
| 5 | `stats_registry` | 24 | 37 + 0 |
| 6 | `secrets` | 25 | 64 + 208 |
| 7 | `paper` | 31 | 54 + 0 |
| 8 | `webpush` | 33 | 38 + 0 |
| 9 | `captures` | 34 | 0 + 373 |
| 10 | `market` | 37 | 0 + 642 |
| 11 | `kv` | 40 | 0 + 366 |
| 12 | `journal_attachments` | 45 | 0 + 323 |
| 13 | `agent_trade` | 48 | 24 + 0 |
| 14 | `main` | 51 | 0 + 0 |
| 15 | `trading` | 58 | 0 + 439 |

The three modules with no pure lines at all (`sessions`, `broker`, `lab_api`) are all handler or
re-export shells: nothing to move, and they are not in any batch below.

## Planned batches

Each batch is a pull request whose wiring diff is checked against 1 500 **pure** lines: that is
the code that changes crate, not the handler that stays. The batches follow the step order —
the money first (67.3 names it), then the metadata, then the adapters — and every batch keeps
the module's own tests with it.


**Batch A — the money and risk core (the step 67.3 batch).** 674 pure lines of 3 191 total, 4 modules

`costs`, `agent_trade`, `lab`, `trading`

**Batch B — the route table.** 1 364 pure lines of 1 651 total, 1 module

`openapi`

**Batch C — metadata with no I/O.** 1 302 pure lines of 1 845 total, 4 modules

`capabilities`, `config`, `source`, `mcp_prompts`

**Batch D — market adapters, first half.** 1 261 pure lines of 2 368 total, 3 modules

`binance`, `oanda`, `bybit`

**Batch E — market adapters, second half.** 1 284 pure lines of 2 481 total, 4 modules

`ctrader`, `fixture`, `market`, `robustness`

**Batch F — statistics and the journal maths.** 1 485 pure lines of 5 058 total, 5 modules

`pricing`, `stats`, `journal`, `experiments`, `journal_export`

**Batch G — journal and kv I/O.** 1 284 pure lines of 8 211 total, 9 modules

`archive`, `sources`, `calendar`, `journal_import`, `ui_bridge`, `proxies`, `candles`, `alerts`, `journal_attachments`

**Batch H — MCP and the wire.** 1 266 pure lines of 4 788 total, 6 modules

`mcp`, `mcp_resources`, `net`, `notifier`, `ws`, `webpush`

**Batch I — auth and accounts.** 613 pure lines of 3 334 total, 5 modules

`auth`, `api_tokens`, `oauth`, `secrets`, `accounts`

**Batch J — what is left: wiring, startup, small surfaces.** 1 393 pure lines of 8 345 total, 19 modules

`agents`, `audit`, `backtest`, `backup`, `broker`, `captures`, `db`, `journal_api`, `kv`, `lab_api`, `lib`, `liveness`, `main`, `manager`, `paper`, `sessions`, `stats_registry`, `trading_api`, `wiring`

Total: 11 926 pure lines across 10 batches, none over 1 500. A batch is done when `cargo test` for the two crates is
green, the moved functions are `pub` in the target crate and the handler keeps one `use` line per
function.

## What this inventory does not claim

- Line counts are a proxy for effort. `ctrader` has 1 005 pure lines in 62 small functions and
  moves in an afternoon; `mcp` has 545 pure lines in 40 functions that call each other and a
  workspace, and moves in a week.
- The split is by module, not by symbol. A module that is half pure and half database
  (`journal`, `archive`, `sources`) is moved in one batch per its pure half, and the handlers
  keep calling the new crate through the same names.
- Nothing here decides the crate count. Whether the destination is `oc-core` (already the WASM
  target of 56.12) or a new crate is the first question of 67.3, not of this table.

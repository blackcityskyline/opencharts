# Shrink result (70.15)

Measured on `main` at `870d0dd` (after sweeps 70.4–70.13 and the ratchet 70.14),
2026-12-21. The delta is against `docs/spikes/shrink-baseline.md` (`6000a33`,
2026-12-16). Report only: no manifest, source, budget or test changed here.

## Method

The measurement method is the 70.1 method, re-run on this tree:

| What | Tool and invocation |
|---|---|
| lines per crate and per directory, production and tests apart | the same tree script: a Rust file under `tests/` is a test file, an inline `#[cfg(test)]` module counts from that line on; a TS file is a test when its name has `.test.` or it lives under `__tests__` |
| duplicate blocks | `npx jscpd@4.3.0 --min-lines 8 --min-tokens 80 --format rust,typescript`, run twice: ignoring `**/tests/**`, `**/__tests__/**`, `**/*.test.ts(x)`, then over everything |
| unused JS exports, types and files | `npx knip@5.88.1 --reporter json` |
| unused Rust dependencies | `cargo machete --json --skip server/crates/oc-core/tests/fixtures --skip-patterns target` (0.10.1) |
| largest files, longest functions | the same script; a function ends at the matching brace |
| modules with fewest tests per line | test lines ÷ production lines per file, inline and separate test files counted |

**Scope note.** The tables below keep 70.1's scope (Rust under `server/`,
TypeScript under `src/`) so that the delta to `6000a33` is like-for-like. After the
70.14 reviewer found that the draft ratchet ignored `examples/`, `scripts/`, JS/TS
extensions and some directories, the CI ratchet now measures the wider repository:
its current ceiling is **126 537 production / 87 034 test lines**, jscpd including
javascript (17/282 production, 18/293 all), knip 175 issue files / 22 unused files /
151 exports / 220 types / 4 unlisted / 1 duplicate, machete 0. The wider tree adds
`scripts/`, `examples/`, root JS/MJS and non-`src` TypeScript (including the 66-line
`server/spikes/quickjs/entry.ts`), which is why its raw line count is higher than
the 70.1-scope numbers below.

## Size, production and tests apart

| Unit | Prod before | Prod now | Δ prod | Tests before | Tests now | Δ tests | Total before | Total now | Δ total |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `ocd` | 38 115 | 43 583 | +5468 | 36 882 | 48 642 | +11760 | 74 997 | 92 225 | +17228 |
| `oc-core` | 5 799 | 7 434 | +1635 | 4 320 | 5 992 | +1672 | 10 119 | 13 426 | +3307 |
| `ocd-cli` | 1 699 | 1 955 | +256 | 786 | 981 | +195 | 2 485 | 2 936 | +451 |
| `server (root files)` | 238 | 238 | 0 | 0 | 0 | 0 | 238 | 238 | 0 |
| **Rust** | **45 851** | **53 210** | **+7359** | **41 988** | **55 615** | **+13627** | **87 839** | **108 825** | **+20986** |
| **TypeScript (`src/`)** | **64 614** | **66 930** | **+2316** | **24 782** | **29 016** | **+4234** | **89 396** | **95 946** | **+6550** |
| **Repository (these two)** | **110 465** | **120 140** | **+9675** | **66 770** | **84 631** | **+17861** | **177 235** | **204 771** | **+27536** |

The repository grew by **27 536 lines**: production **+9 675 (+8.8%)**, tests
**+17 861 (+26.7%)**. Rust accounts for 20 986 of that growth and TypeScript
6 550. Of the Rust test lines, **40 891 are integration tests** under
`server/crates/*/tests/` and **14 724 are inline `#[cfg(test)]` modules** (from
30 363 and 11 625). So **Rust is 51% tests** (55 615 of 108 825), and `ocd` is
53% tests on its own (48 642 of 92 225), up from 48% and 49% at baseline.

TypeScript, production lines by directory (top of the tree):

| Directory/file | Before | Now | Δ |
|---|---:|---:|---:|
| `src/pages/trading` | 21 154 | 21 652 | +498 |
| `src/lib/chart-plugins` | 6 614 | 6 700 | +86 |
| `src/lib/indicator-plugins` | 2 032 | 2 741 | +709 |
| `src/ocd/TradingGuard.tsx` | 1 927 | 1 958 | +31 |
| `src/sdk/strategy` | 1 899 | 1 917 | +18 |
| `src/hyperliquid/ui` | 1 702 | 1 702 | 0 |
| `src/components/trading-dialogs` | 1 311 | 1 321 | +10 |
| `src/components/trading` | 1 058 | 1 152 | +94 |
| `src/services/demo` | 1 055 | 1 069 | +14 |
| `src/sdk/runtime.ts` | 950 | 1 031 | +81 |
| `src/hyperliquid/wallet` | 983 | 983 | 0 |
| `src/hyperliquid/trading.ts` | 945 | 945 | 0 |
| `src/hyperliquid/compliance` | 843 | 843 | 0 |
| `src/services/api` | 821 | 821 | 0 |
| `src/terminal/context.tsx` | 801 | 815 | +14 |
| `src/pages/TradingPage.tsx` | 794 | 800 | +6 |
| `src/lib/settings-sync.ts` | 430 | 649 | +219 |
| `src/services/store.tsx` | 607 | 647 | +40 |

TypeScript tests live centrally rather than beside the production directories.
The largest test files/directories moved as follows:

| Test file/dir | Before | Now | Δ |
|---|---:|---:|---:|
| `src/hyperliquid/__tests__` | 6 599 | 6 604 | +5 |
| `src/__tests__/strategy-api.test.ts` | 746 | 925 | +179 |
| `src/__tests__/ocd-trading-ui.test.tsx` | 584 | 631 | +47 |
| `src/__tests__/engine.test.ts` | 449 | 509 | +60 |
| `src/__tests__/sdk-indicator.test.tsx` | 300 | 445 | +145 |
| `src/__tests__/chart-switch.test.tsx` | 299 | 419 | +120 |
| `src/__tests__/check-shrink.test.ts` | 0 | 150 | +150 |

## Duplicate blocks (jscpd, 8 lines or 80 tokens)

| Run | Clones before | Clones now | Δ | Duplicated lines before | Duplicated lines now | Δ | Share before | Share now |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| production only | 21 | 17 | -4 | 359 | 282 | -77 | 0.55% | 0.39% |
| tests included | 110 | 18 | -92 | 2 410 | 293 | -2117 | 2.33% | 0.26% |

By language: production **8 TS / 9 Rust** (from 8 TS / 13 Rust); with tests
**8 TS / 10 Rust** (from 16 TS / 94 Rust). The four largest current blocks:

| Lines | First | Second |
|---|---|---|
| 29 | `ocd/src/binance.rs:224` | `ocd/src/bybit.rs:281` |
| 23 | `src/lib/chart-plugins/delta-tooltip/delta-tooltip.ts:132` | `src/lib/chart-plugins/tooltip/tooltip.ts:132` |
| 21 | `ocd/src/scripts.rs:645` | `ocd/src/scripts.rs:565` |
| 21 | `src/services/replay.ts:17` | `src/services/api/accounts.ts:101` |

The test-fixture duplication that dominated the baseline (2 410 lines, 94 Rust
clones) is almost gone: **293 lines and 18 clones** with tests. Production
duplication fell by 21% in lines (359 → 282), still concentrated in the
`binance.rs`/`bybit.rs` pair (29, 15, 12 and 11 lines), repeated `ta.ts` blocks
(20, 20, 19, 19), `scripts.rs` (21 and 17) and `backup.rs` vs `ocd-cli/backup.rs`
(20).

## Unused code

- `knip`: **175 issue-bearing files** (162 under `src/`; same count as the
  baseline's 175 "files it cannot reach"), **22 files in knip's actual unused
  `files` list** (now reported separately as `knip_unused_files`), **151 unused
  exports** (from 148, +3), **220 unused types** (from 216, +4), 4 unlisted
  dependencies (unchanged), 1 duplicate dependency (unchanged).
  Caveat unchanged: knip cannot see dynamic imports, `e2e/` and the `scripts/`
  CLIs, so the file count is still a triage list, not 175 deletions.
- `cargo machete`: **no unused dependency** in any real crate; the single fixture
  hit is skipped by the ratchet invocation. Same as baseline.

## The 30 largest files

Rust, production + inline tests (integration test files under `tests/` are
excluded, they are counted with the tests):

| # | File | Before total (P+T) | Now total (P+T) | Δ total |
|---:|---|---:|---:|---:|
| 1 | `server/crates/oc-core/src/broker.rs` | 2 749 (1 496+1 253) | 4 487 (2 287+2 200) | +1738 |
| 2 | `server/crates/ocd/src/archive.rs` | 2 554 (656+1 898) | 2 595 (687+1 908) | +41 |
| 3 | `server/crates/ocd/src/ctrader_broker.rs` | 1 332 (1 184+148) | 2 547 (2 399+148) | +1215 |
| 4 | `server/crates/ocd/src/gateway_broker.rs` | new | 2 252 (2 192+60) | new |
| 5 | `server/crates/ocd/src/mcp.rs` | 1 821 (1 726+95) | 2 139 (2 044+95) | +318 |
| 6 | `server/crates/ocd/src/ctrader.rs` | 1 979 (1 833+146) | 2 084 (1 847+237) | +105 |
| 7 | `server/crates/ocd/src/trading_api.rs` | 1 005 (1 005+0) | 1 963 (1 963+0) | +958 |
| 8 | `server/crates/ocd/src/journal.rs` | 1 455 (894+561) | 1 765 (1 026+739) | +310 |
| 9 | `server/crates/ocd/src/backtest.rs` | 1 390 (873+517) | 1 570 (162+1 408) | +180 |
| 10 | `server/crates/ocd/src/pricing.rs` | 1 510 (1 001+509) | 1 563 (1 036+527) | +53 |
| 11 | `server/crates/ocd/src/accounts.rs` | 1 416 (1 416+0) | 1 529 (1 529+0) | +113 |
| 12 | `server/crates/ocd/src/sources.rs` | 1 458 (1 458+0) | 1 460 (1 460+0) | +2 |
| 13 | `server/crates/ocd/src/experiments.rs` | 967 (761+206) | 1 414 (962+452) | +447 |
| 14 | `server/crates/ocd/src/proxies.rs` | 1 198 (1 198+0) | 1 204 (1 204+0) | +6 |
| 15 | `server/crates/oc-core/src/stepper.rs` | 1 144 (564+580) | 1 144 (564+580) | 0 |
| 16 | `server/crates/oc-core/src/stats.rs` | 1 050 (813+237) | 1 113 (824+289) | +63 |
| 17 | `server/crates/ocd/src/capabilities.rs` | 994 (889+105) | 1 085 (980+105) | +91 |
| 18 | `server/crates/ocd/src/agent_trade.rs` | 1 025 (1 002+23) | 1 072 (1 049+23) | +47 |
| 19 | `server/crates/ocd/src/journal_api.rs` | 992 (992+0) | 1 065 (1 065+0) | +73 |
| 20 | `server/crates/ocd/src/costs.rs` | 1 036 (1 036+0) | 1 036 (1 036+0) | 0 |
| 21 | `server/crates/ocd/src/mcp_resources.rs` | 949 (880+69) | 975 (895+80) | +26 |
| 22 | `server/crates/ocd/src/scripts.rs` | new | 967 (967+0) | new |
| 23 | `server/crates/ocd/src/auth.rs` | 888 (831+57) | 932 (875+57) | +44 |
| 24 | `server/crates/ocd/src/lib.rs` | 826 (217+609) | 927 (236+691) | +101 |
| 25 | `server/crates/ocd/src/api_tokens.rs` | 872 (839+33) | 880 (847+33) | +8 |
| 26 | `server/crates/ocd/src/reconcile.rs` | new | 829 (729+100) | new |
| 27 | `server/crates/ocd/src/bybit.rs` | 948 (194+754) | 779 (174+605) | -169 |
| 28 | `server/crates/ocd/src/calendar.rs` | 748 (748+0) | 748 (748+0) | 0 |
| 29 | `server/crates/oc-core/src/gateway.rs` | new | 740 (740+0) | new |
| 30 | `server/crates/ocd/src/journal_export.rs` | new | 719 (614+105) | new |

TypeScript production files, the 15 largest:

| # | File | Before | Now | Δ |
|---:|---|---:|---:|---:|
| 1 | `src/pages/trading/ChartPanel.tsx` | 2 861 | 2 877 | +16 |
| 2 | `src/ocd/TradingGuard.tsx` | 1 927 | 1 958 | +31 |
| 3 | `src/sdk/strategy/run.ts` | 1 374 | 1 378 | +4 |
| 4 | `src/pages/trading/ChartSettingsDialog.tsx` | 1 254 | 1 272 | +18 |
| 5 | `src/pages/trading/IndicatorLegends.tsx` | 1 039 | 1 191 | +152 |
| 6 | `src/lib/chart-plugins/drawing-tools/manager.ts` | 1 043 | 1 043 | 0 |
| 7 | `src/sdk/runtime.ts` | 950 | 1 031 | +81 |
| 8 | `src/hyperliquid/trading.ts` | 945 | 945 | 0 |
| 9 | `src/pages/trading/ChartGrid.tsx` | 888 | 922 | +34 |
| 10 | `src/pages/trading/ChartToolbar.tsx` | 914 | 914 | 0 |
| 11 | `src/pages/trading/DrawingToolsOverlay.tsx` | 815 | 815 | 0 |
| 12 | `src/terminal/context.tsx` | 801 | 815 | +14 |
| 13 | `src/lib/indicator-plugins/sdk-scripts.ts` | new | 812 | new |
| 14 | `src/pages/TradingPage.tsx` | 794 | 800 | +6 |
| 15 | `src/pages/trading/constants.ts` | 711 | 711 | 0 |

## The 30 longest functions

Rust, inline test modules excluded:

| # | Lines | Δ | Where | Function |
|---:|---:|---:|---|---|
| 1 | 559 | +91 | `server/crates/ocd/src/capabilities.rs:86` | `all` |
| 2 | 308 | new | `server/crates/ocd/src/ctrader_broker.rs:1457` | `resolve_unknown` |
| 3 | 307 | new | `server/crates/ocd/src/trading_api.rs:869` | `submit_paper` |
| 4 | 275 | -42 | `server/crates/ocd/src/journal_import.rs:325` | `import` |
| 5 | 247 | new | `server/crates/ocd/src/gateway_broker.rs:1390` | `place` |
| 6 | 223 | 0 | `server/crates/ocd/src/api_tokens.rs:317` | `create` |
| 7 | 220 | +12 | `server/crates/ocd/src/accounts.rs:968` | `patch` |
| 8 | 205 | +75 | `server/crates/ocd/src/mcp.rs:573` | `execute` |
| 9 | 204 | +71 | `server/crates/ocd/src/ctrader_broker.rs:936` | `place` |
| 10 | 195 | new | `server/crates/ocd/src/gateway_broker.rs:1077` | `convert_event` |
| 11 | 193 | new | `server/crates/ocd/src/gateway_broker.rs:1996` | `resolve_unknown` |
| 12 | 179 | 0 | `server/crates/ocd/src/ctrader.rs:1284` | `spots` |
| 13 | 176 | 0 | `server/crates/ocd/src/proxies.rs:937` | `socks_connect` |
| 14 | 169 | 0 | `server/crates/ocd/src/mcp_prompts.rs:74` | `all` |
| 15 | 158 | -9 | `server/crates/ocd/src/mcp_resources.rs:596` | `render` |
| 16 | 157 | +28 | `server/crates/ocd/src/journal_api.rs:599` | `stats` |
| 17 | 155 | 0 | `server/crates/ocd/src/sources.rs:1306` | `import_env` |
| 18 | 154 | +2 | `server/crates/ocd/src/api_tokens.rs:693` | `require` |
| 19 | 153 | 0 | `server/crates/ocd/src/pricing.rs:805` | `run` |
| 20 | 148 | +11 | `server/crates/ocd-cli/src/backup.rs:293` | `pull` |
| 21 | 147 | 0 | `server/crates/ocd/src/capabilities.rs:655` | `browser_all` |
| 22 | 145 | new | `server/crates/ocd/src/ctrader_broker.rs:721` | `deal_events` |
| 23 | 142 | +7 | `server/crates/ocd/src/wiring.rs:253` | `poll` |
| 24 | 140 | +1 | `server/crates/ocd/src/ws.rs:163` | `run` |
| 25 | 139 | 0 | `server/crates/oc-core/src/manage.rs:251` | `on_tick` |
| 26 | 138 | +3 | `server/crates/oc-core/src/broker.rs:1821` | `place` |
| 27 | 138 | new | `server/crates/ocd/src/journal_export.rs:367` | `load` |
| 28 | 137 | new | `server/crates/oc-core/src/journal.rs:212` | `build_trade` |
| 29 | 133 | new | `server/crates/ocd/src/experiments.rs:819` | `import` |
| 30 | 133 | new | `server/crates/ocd/src/journal.rs:155` | `ingest_events` |

TypeScript:

| # | Lines | Δ | Where | Component |
|---:|---:|---:|---|---|
| 1 | 1 541 | +9 | `src/pages/trading/ChartPanel.tsx:1278` | `ChartPanel` |
| 2 | 844 | 0 | `src/hyperliquid/trading.ts:102` | `createHyperliquidTrading` |
| 3 | 745 | +23 | `src/sdk/strategy/run.ts:634` | `runStrategy` |
| 4 | 673 | +5 | `src/pages/TradingPage.tsx:127` | `TradingPage` |
| 5 | 669 | +14 | `src/terminal/context.tsx:147` | `TerminalProvider` |
| 6 | 551 | +16 | `src/pages/trading/LabPanel.tsx:57` | `LabPanel` |
| 7 | 485 | 0 | `src/hyperliquid/ui/HlOrderPanel.tsx:161` | `HlOrderPanel` |
| 8 | 482 | +80 | `src/pages/trading/TradeDetailDrawer.tsx:46` | `TradeDetailDrawer` |
| 9 | 458 | 0 | `src/pages/trading/OrderPanel.tsx:71` | `GenericOrderPanel` |
| 10 | 442 | +18 | `src/components/trading-dialogs/PositionModifyDialog.tsx:42` | `PositionModifyDialog` |
| 11 | 398 | +34 | `src/pages/trading/ChartGrid.tsx:525` | `ChartGrid` |
| 12 | 396 | +38 | `src/components/MobileTradingPanel.tsx:56` | `MobileTradingPanel` |
| 13 | 393 | +150 | `src/pages/trading/IndicatorLegends.tsx:211` | `SourceDialog` |
| 14 | 383 | new | `src/lib/indicator-plugins/builtin-sources.ts:45` | `builtinSeedSource` |
| 15 | 367 | 0 | `src/hyperliquid/marketData.ts:110` | `createHyperliquidMarketData` |
| 16 | 358 | +2 | `src/pages/trading/OcdJournalPanel.tsx:140` | `OcdJournalPanel` |
| 17 | 349 | +32 | `src/components/trading-dialogs/TradeJournalPanel.tsx:45` | `TradeJournalPanel` |
| 18 | 345 | 0 | `src/pages/trading/DataSourcesPanel.tsx:268` | `DataSourcesTab` |
| 19 | 334 | 0 | `src/pages/trading/IndicatorLegends.tsx:837` | `IndicatorLegends` |
| 20 | 329 | +10 | `src/pages/trading/useIndicators.ts:332` | `useIndicators` |
| 21 | 320 | +23 | `src/ocd/TradingGuard.tsx:1092` | `NewAccountForm` |
| 22 | 320 | 0 | `src/pages/trading/PositionsPanel.tsx:133` | `PositionsPanel` |
| 23 | 309 | 0 | `src/pages/trading/BottomPanel.tsx:84` | `BottomPanel` |
| 24 | 295 | +1 | `src/pages/trading/ProxiesPanel.tsx:35` | `ProxiesPanel` |
| 25 | 283 | 0 | `src/lib/trading-store.ts:199` | `createTradingStore` |
| 26 | 281 | +7 | `src/pages/trading/ChartSettingsDialog.tsx:900` | `JournalTab` |
| 27 | 280 | 0 | `src/components/trading/PlansSettings.tsx:28` | `PlansSettings` |
| 28 | 277 | 0 | `src/pages/trading/NewsOverlay.tsx:20` | `NewsOverlay` |
| 29 | 272 | 0 | `src/ocd/TradingGuard.tsx:1437` | `TokensTab` |
| 30 | 255 | 0 | `src/components/trading/RiskBar.tsx:60` | `RiskBar` |

## Modules with the fewest tests per line

`ocd/src`, files over 300 production lines with no inline test module (the same
shape of list as 70.1; integration tests live in separate route files):
`trading_api.rs` (1 963), `accounts.rs` (1 529), `sources.rs` (1 460),
`proxies.rs` (1 204), `journal_api.rs` (1 065), `costs.rs` (1 036),
`scripts.rs` (967), `calendar.rs` (748), `journal_attachments.rs` (598),
`trading.rs` (568), `backup.rs` (536), `users.rs` (519), `ui_bridge.rs` (436),
`captures.rs` (352), `lab_api.rs` (347), `kv.rs` (340). That is still 16
modules, and their production is larger than the baseline list.

TS has the same central shape as before: `src/pages/trading` holds 21 652
production lines and no test file, while `src/__tests__/` and
`src/hyperliquid/__tests__/` hold the tests. The largest are
`src/hyperliquid/__tests__` (6 604) and `src/__tests__/strategy-api.test.ts`
(925).

## Bugs found by the sweep (70.4–70.13)

The batch reports in `docs/reviews/batch-*.md` record **87 defect fixes** with
a red test first across batches A–I, plus **3 follow-up/test commits** in the
same sections. Batch J separately records **9 flake/test-integrity fix groups**
(the four flakes named by 70.13 plus parallel environment mutation, timing
fences, weak assertions and a duplicated helper). Open findings stay recorded
in the individual batch tables; this count is the fixed product defects whose
red tests are in the repository.

| Batch | Defect fixes | Notes |
|---|---:|---|
| A money | 7 | one extra test-follow-up commit (`4a654ad`) |
| B identity | 4 | |
| C feeds | 1 | configured-account fall-through |
| D alerts | 3 | empty push body, dropped-tab spin, logged capability URL |
| E backtest | 12 | includes one `spawn_blocking` fix covered by an existing test |
| F agent | 8 | |
| G chart | 22 | |
| H shell | 9 | |
| I SDK/tooling | 21 | plus 2 artifact/test follow-ups (`3b6f77d`, `5b01e8b`) |
| J tests | 0 | 9 flake/test-integrity fix groups, not product defects |
| **Total** | **87** | **+3 follow-ups; 9 test/flake groups in J** |

## The 10 biggest remaining findings, ranked

1. **The codebase still grew substantially during the shrink pass.** Production
   is **+9 675 lines (+8.8%)** and tests **+17 861 (+26.7%)**, a net **+27 536
   lines** over the baseline. The sweep fixed bugs and removed duplication but
   did not make the tree smaller.
2. **The money/core files are the biggest and fastest-growing.** `broker.rs` is
   now 4 487 lines (2 287 production + 2 200 inline tests, +1 738);
   `ctrader_broker.rs` 2 547 (+1 215); new `gateway_broker.rs` 2 252; new
   `trading_api.rs` production block reaches 1 963 (+958). The production risk
   is concentrated in the code the roadmap cares most about.
3. **Duplication is much lower but still lives in the venue and SDK pairs.**
   Production 359 → 282 duplicated lines (21 → 17 clones); `binance.rs` /
   `bybit.rs` still share four blocks (29, 15, 12, 11 lines), `ta.ts` repeats
   four ~20-line blocks, and `scripts.rs` repeats 21 and 17 lines. Tests dropped
   from 2 410 to 293 duplicated lines.
4. **`ChartPanel.tsx` remains the largest TS file at 2 877 lines with a
   1 541-line `ChartPanel` component** (grew again by +16/+9), and
   `IndicatorLegends.tsx` jumped +152 to 1 191 with a 393-line `SourceDialog`.
   Splitting these is still the largest frontend readability win.
5. **Rust's longest functions are now in the broker/API paths.**
   `capabilities.rs::all` is 559 lines (+91), and new functions
   `ctrader_broker::resolve_unknown` (308), `trading_api::submit_paper` (307),
   `gateway_broker::place` (247) and `mcp::execute` (205) entered the top ten.
   The old 1 219-line `openapi::protected_routes` is gone from the top 30 after
   the route-table-as-data refactor — that is the one large win.
6. **16 `ocd/src` modules over 300 production lines still have no inline
   tests**: `trading_api.rs` 1 963, `accounts.rs` 1 529, `sources.rs` 1 460,
   `proxies.rs` 1 204, `journal_api.rs` 1 065, `costs.rs` 1 036 and ten more.
   Integration route suites cover part of it, but the largest production
   modules remain the least locally tested.
7. **Knip's dead-surface count went up, not down**: unused exports 148 → 151
   (+3), unused types 216 → 220 (+4), 22 files in knip's unused-file list and
   175 issue-bearing files (162 under `src/`). The ratchet now freezes these
   numbers, so the next cleanup should lower them rather than make the ceiling
   permanent.
8. **The indicator plugin directory is the fastest-growing TS area**:
   `src/lib/indicator-plugins` grew +709 production lines to 2 741, with new
   `sdk-scripts.ts` at 812 lines and the new 383-line `builtinSeedSource`.
   That is appropriate feature growth, but it now needs the same test-per-line
   attention as the trading pages.
9. **Rust is majority tests and the mass is concentrated in the largest
   files**: 55 615 test lines out of 108 825 (51%), 40 891 integration + 14 724
   inline. `broker.rs` alone carries 2 200 inline test lines and `archive.rs`
   1 908; test growth (+13 627) outpaces production growth (+7 359).
10. **The CI ratchet ceiling is the current tree, not the baseline**: 126 537
    production / 87 034 test lines, 151 exports / 220 types, 17/282 jscpd
    production clones/lines. Growth is now blocked, but shrinking the budget
    back toward `6000a33` requires a focused deletion pass; the next step
    should lower `scripts/shrink-budget.json` by hand after each cleanup.

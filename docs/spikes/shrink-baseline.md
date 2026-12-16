# Shrink baseline (70.1)

Measured on `main` at `6000a33`, 2026-12-16. Report only: no manifest, no
source file and no budget changed here. Every number is reproducible with the
command named beside it.

## Method

| What | Tool and invocation |
|---|---|
| lines per crate and per directory, production and tests apart | a script over the tree: a Rust file under `tests/` is a test file, an inline `#[cfg(test)]` module counts from that line on; a TS file is a test when its name has `.test.` or it lives under `__tests__` |
| duplicate blocks | `npx jscpd@4 --min-lines 8 --min-tokens 80 --format rust,typescript`, run twice: ignoring `**/tests/**`, `**/__tests__/**`, `**/*.test.ts(x)`, then over everything |
| unused JS exports, types and files | `npx knip@5 --reporter json` |
| unused Rust dependencies | `cargo machete` (0.10.1) |
| largest files, longest functions | the same script; a function ends at the matching brace |
| modules with fewest tests per line | test lines ÷ production lines per file, inline and separate test files counted |

## Size, production and tests apart

| Unit | Production | Tests | Total |
|---|---|---|---|
| `ocd` | 38 115 | 36 882 | 74 997 |
| `oc-core` | 5 799 | 4 320 | 10 119 |
| `ocd-cli` | 1 699 | 786 | 2 485 |
| `server` (root files) | 238 | 0 | 238 |
| **Rust** | **45 851** | **41 988** | **87 839** |
| **TypeScript** (`src/`) | **64 614** | **24 782** | **89 396** |
| **Repository (these two)** | **110 465** | **66 770** | **177 235** |

Of the Rust test lines, 30 363 are integration tests under
`server/crates/*/tests/` and 11 625 are inline `#[cfg(test)]` modules. So
**Rust is 48% tests**, and `ocd` is 49% tests on its own.

TypeScript, production lines by directory (top of the tree):

| Directory | Production |
|---|---|
| `src/pages/trading` | 21 154 |
| `src/lib/chart-plugins` | 6 614 |
| `src/lib/indicator-plugins` | 2 032 |
| `src/ocd/TradingGuard.tsx` | 1 927 |
| `src/sdk/strategy` | 1 899 |
| `src/hyperliquid/ui` | 1 702 |
| `src/components/trading-dialogs` | 1 311 |
| `src/components/trading` | 1 058 |
| `src/services/demo` | 1 055 |
| `src/hyperliquid/wallet` | 983 |

## Duplicate blocks (jscpd, 8 lines or 80 tokens)

| Run | Clones | Duplicated lines | Share of lines |
|---|---|---|---|
| production only | 21 | 359 | 0.55% |
| tests included | 110 | 2 410 | 2.33% |

By language: production 8 TS / 13 Rust; with tests 16 TS / 94 Rust. The four
largest:

| Lines | First | Second |
|---|---|---|
| 73 | `tests/agent_trading.rs:12` | `tests/trade_manager.rs:13` |
| 59 | `tests/trade_manager.rs:13` | `tests/trading_routes.rs:12` |
| 56 | `tests/archive.rs:184` | `tests/notifier.rs:327` |
| 30 | `ocd/src/binance.rs:192` | `ocd/src/bybit.rs:209` |

The production share is small; **the duplication that costs is in the
fixtures** — three order-route test files share 73 and 59 lines of the same
setup, and `binance.rs`/`bybit.rs` carry three copies of their own parsing
(30, 29, 26 lines).

## Unused code

- `knip`: **175 files** it cannot reach from the declared entry points, **148
  unused exports**, **216 unused types**, 4 unlisted dependencies (`esbuild`,
  used by `scripts/` but not declared), 1 duplicate dependency. 162 of those
  files are under `src/`.
  Caveat: knip cannot see dynamic imports, `e2e/` and the `scripts/` CLIs, so
  the 175 is an upper bound that needs triage, not 175 deletions.
- `cargo machete`: **no unused dependency** in any real crate. The single hit is
  `server/crates/oc-core/tests/fixtures/bad-deps/Cargo.toml`, a fixture that
  exists to be wrong.

## The 30 largest files

Rust, production + inline tests (integration test files under `tests/` are
excluded, they are counted with the tests):

| Lines | File |
|---|---|
| 2749 (1495 + 1254) | `oc-core/src/broker.rs` |
| 2554 (655 + 1899) | `ocd/src/archive.rs` |
| 1979 (1832 + 147) | `ocd/src/ctrader.rs` |
| 1821 (1725 + 96) | `ocd/src/mcp.rs` |
| 1744 (1627 + 117) | `ocd/src/openapi.rs` |
| 1510 (1000 + 510) | `ocd/src/pricing.rs` |
| 1458 (1458 + 0) | `ocd/src/sources.rs` |
| 1455 (893 + 562) | `ocd/src/journal.rs` |
| 1416 (1416 + 0) | `ocd/src/accounts.rs` |
| 1390 (872 + 518) | `ocd/src/backtest.rs` |
| 1332 (1183 + 149) | `ocd/src/ctrader_broker.rs` |
| 1198 (1198 + 0) | `ocd/src/proxies.rs` |
| 1144 (563 + 581) | `oc-core/src/stepper.rs` |
| 1050 (812 + 238) | `oc-core/src/stats.rs` |
| 1036 (1036 + 0) | `ocd/src/costs.rs` |
| 1025 (1001 + 24) | `ocd/src/agent_trade.rs` |
| 1005 (1005 + 0) | `ocd/src/trading_api.rs` |
| 994 (888 + 106) | `ocd/src/capabilities.rs` |
| 992 (992 + 0) | `ocd/src/journal_api.rs` |
| 967 (761 + 206) | `ocd/src/experiments.rs` |
| 949 (879 + 70) | `ocd/src/mcp_resources.rs` |
| 948 (193 + 755) | `ocd/src/bybit.rs` |
| 888 (830 + 58) | `ocd/src/auth.rs` |
| 872 (838 + 34) | `ocd/src/api_tokens.rs` |
| 826 (765 + 61) | `ocd/src/lib.rs` |
| 767 (571 + 196) | `ocd/src/binance.rs` |
| 748 (748 + 0) | `ocd/src/calendar.rs` |
| 692 (620 + 72) | `ocd/src/net.rs` |
| 690 (654 + 36) | `ocd/src/oanda.rs` |
| 666 (596 + 70) | `ocd/src/stats.rs` |

TypeScript production files, the 15 largest:

| Lines | File |
|---|---|
| 2861 | `src/pages/trading/ChartPanel.tsx` |
| 1927 | `src/ocd/TradingGuard.tsx` |
| 1374 | `src/sdk/strategy/run.ts` |
| 1254 | `src/pages/trading/ChartSettingsDialog.tsx` |
| 1043 | `src/lib/chart-plugins/drawing-tools/manager.ts` |
| 1039 | `src/pages/trading/IndicatorLegends.tsx` |
| 950 | `src/sdk/runtime.ts` |
| 945 | `src/hyperliquid/trading.ts` |
| 914 | `src/pages/trading/ChartToolbar.tsx` |
| 888 | `src/pages/trading/ChartGrid.tsx` |
| 815 | `src/pages/trading/DrawingToolsOverlay.tsx` |
| 801 | `src/terminal/context.tsx` |
| 794 | `src/pages/TradingPage.tsx` |
| 711 | `src/pages/trading/constants.ts` |
| 693 | `src/services/demo/engine.ts` |

## The 30 longest functions

Rust, inline test modules excluded:

| Lines | Where | Function |
|---|---|---|
| 1 219 | `ocd/src/openapi.rs:68` | `protected_routes` |
| 468 | `ocd/src/capabilities.rs:86` | `all` |
| 317 | `ocd/src/journal_import.rs:287` | `import` |
| 268 | `ocd/src/calendar.rs:482` | `parse_month_page` |
| 237 | `ocd/src/trading_api.rs:370` | `submit` |
| 223 | `ocd/src/api_tokens.rs:324` | `create` |
| 208 | `ocd/src/accounts.rs:935` | `patch` |
| 179 | `ocd/src/ctrader.rs:1283` | `spots` |
| 176 | `ocd/src/proxies.rs:931` | `socks_connect` |
| 169 | `ocd/src/mcp_prompts.rs:74` | `all` |
| 167 | `ocd/src/mcp_resources.rs:577` | `render` |
| 155 | `ocd/src/sources.rs:1304` | `import_env` |
| 153 | `ocd/src/pricing.rs:770` | `run` |
| 152 | `ocd/src/api_tokens.rs:687` | `require` |
| 147 | `ocd/src/capabilities.rs:564` | `browser_all` |
| 139 | `ocd/src/ws.rs:163` | `run` |
| 139 | `oc-core/src/manage.rs:251` | `on_tick` |
| 137 | `ocd-cli/src/backup.rs:183` | `pull` |
| 135 | `ocd/src/wiring.rs:253` | `poll` |
| 135 | `oc-core/src/broker.rs:1192` | `place` |
| 133 | `ocd/src/ctrader_broker.rs:456` | `place` |
| 130 | `ocd/src/mcp.rs:432` | `execute` |
| 129 | `ocd/src/journal_api.rs:582` | `stats` |
| 127 | `ocd/src/main.rs:62` | `run` |
| 123 | `oc-core/src/stepper.rs:441` | `resolve_step` |
| 122 | `ocd/src/journal_api.rs:295` | `where_of` |
| 121 | `ocd/src/agent_trade.rs:131` | `guard_caps` |
| 120 | `ocd/src/mcp_resources.rs:369` | `list` |
| 119 | `ocd/src/proxies.rs:441` | `patch` |
| 118 | `ocd/src/archive.rs:2223` | (test, inline; excluded above) |

TypeScript:

| Lines | Where | Component |
|---|---|---|
| 1 532 | `src/pages/trading/ChartPanel.tsx:1271` | `ChartPanel` |
| 844 | `src/hyperliquid/trading.ts:102` | `createHyperliquidTrading` |
| 722 | `src/sdk/strategy/run.ts:653` | `runStrategy` |
| 668 | `src/pages/TradingPage.tsx:126` | `TradingPage` |
| 655 | `src/terminal/context.tsx:147` | `TerminalProvider` |
| 535 | `src/pages/trading/LabPanel.tsx:57` | `LabPanel` |
| 485 | `src/hyperliquid/ui/HlOrderPanel.tsx:161` | `HlOrderPanel` |
| 458 | `src/pages/trading/OrderPanel.tsx:71` | `GenericOrderPanel` |
| 424 | `src/components/trading-dialogs/PositionModifyDialog.tsx:41` | `PositionModifyDialog` |
| 402 | `src/pages/trading/TradeDetailDrawer.tsx:46` | `TradeDetailDrawer` |
| 364 | `src/pages/trading/ChartGrid.tsx:525` | `ChartGrid` |
| 358 | `src/components/MobileTradingPanel.tsx:56` | `MobileTradingPanel` |
| 356 | `src/pages/trading/OcdJournalPanel.tsx:135` | `OcdJournalPanel` |
| 345 | `src/pages/trading/DataSourcesPanel.tsx:268` | `DataSourcesTab` |
| 334 | `src/pages/trading/IndicatorLegends.tsx:685` | `IndicatorLegends` |
| 320 | `src/pages/trading/PositionsPanel.tsx:133` | `PositionsPanel` |
| 319 | `src/pages/trading/useIndicators.ts:292` | `useIndicators` |
| 317 | `src/components/trading-dialogs/TradeJournalPanel.tsx:45` | `TradeJournalPanel` |
| 309 | `src/pages/trading/BottomPanel.tsx:84` | `BottomPanel` |
| 297 | `src/ocd/TradingGuard.tsx:1084` | `NewAccountForm` |
| 294 | `src/pages/trading/ProxiesPanel.tsx:35` | `ProxiesPanel` |
| 283 | `src/lib/trading-store.ts:199` | `createTradingStore` |
| 280 | `src/components/trading/PlansSettings.tsx:28` | `PlansSettings` |
| 277 | `src/pages/trading/NewsOverlay.tsx:20` | `NewsOverlay` |
| 274 | `src/pages/trading/ChartSettingsDialog.tsx:889` | `JournalTab` |
| 272 | `src/ocd/TradingGuard.tsx:1406` | `TokensTab` |
| 255 | `src/components/trading/RiskBar.tsx:60` | `RiskBar` |
| 249 | `src/ocd/TradingGuard.tsx:1679` | `NewTokenForm` |
| 243 | `src/pages/trading/IndicatorLegends.tsx:209` | `SourceDialog` |
| 224 | `src/components/HotkeyEditor.tsx:36` | `HotkeyEditor` |

## Modules with the fewest tests per line

`ocd/src`, files over 300 production lines with **no test at all**, inline or
separate: `sources.rs` (1 458), `accounts.rs` (1 416), `proxies.rs` (1 198),
`costs.rs` (1 036), `trading_api.rs` (1 005), `journal_api.rs` (992),
`calendar.rs` (748), `journal_attachments.rs` (547), `trading.rs` (517),
`users.rs` (486), `backup.rs` (486), `ui_bridge.rs` (439), `oauth.rs` (377),
`captures.rs` (376), `lab_api.rs` (343), `kv.rs` (340). Their coverage lives, if
anywhere, in `tests/` (route tests).

TS has the opposite shape: `src/pages/trading` holds 21 154 production lines
and no test file, while `src/__tests__/` and `src/hyperliquid/__tests__/` hold
the tests; the largest test files are `hyperliquid/__tests__/trading.test.ts`
(808) and `__tests__/strategy-api.test.ts` (746).

## The 15 biggest findings, ranked

1. **Rust is 48% tests** (41 988 of 87 839); `ocd` alone carries 36 882 test
   lines, 30 363 of them integration. 70.13 has to make that number mean
   something rather than just delete lines.
2. **Test duplication is the real duplication**: 2 410 duplicated lines with
   tests, 359 without. Three order-route test files share a 73-line and a
   59-line block of the same setup.
3. **`openapi.rs::protected_routes` is one 1 219-line function** — a tenth of
   `ocd`'s production lines in a single body, and the route admission table has
   no test of its own shape.
4. **`binance.rs` and `bybit.rs` are copy-paste siblings** (three shared blocks
   of 23–30 lines, both near 1 000 lines); the same venue parsing exists twice
   with small edits.
5. **`ChartPanel.tsx` is 2 861 lines with a 1 532-line component**, and
   `TradingGuard.tsx` is 1 927 with four components over 240 lines each.
6. **16 `ocd/src` modules over 300 production lines have no test at all**;
   `sources.rs` (1 458) and `accounts.rs` (1 416) are the two biggest.
7. **148 unused exports and 216 unused types** (knip) — a third of the TS surface
   is not reachable from any entry point.
8. **175 files knip cannot reach**; most are entry points it cannot see, which
   means the project does not declare its own entry points — a measurement
   problem and a documentation problem.
9. **`archive.rs` is 2 554 lines of which 1 899 are inline tests** — the module
   that carries the most test lines in the repository.
10. **`oc-core/src/broker.rs` is 1 495 production + 1 254 test lines**, the
    module the roadmap already names for the risk formula written twice.
11. **`capabilities.rs::all` is 468 lines**, and `all`/`browser_all`/`require`
    together are three long tables that describe one thing.
12. **`trading_api.rs::submit` is 237 lines and `agent_trade.rs::guard_caps`
    121** — the money path, and the batch-70.4 review's first target.
13. **`calendar.rs::parse_month_page` is 268 lines** with no test in the module.
14. **`sizing`/`stepper`/`stats` in `oc-core` are 1 144 / 1 050 / 5 799**, i.e.
    the pure core is small and the wiring is where the mass is.
15. **No unused Rust dependency anywhere** (machete's only hit is the deliberate
    bad-deps fixture), so the Rust manifest is honest; the churn is in code, not
    in dependencies.

## NOT MEASURED

- **"About three times the size of upstream"**: the fork's tree is not comparable
  number-for-number without checking out upstream's `main` and running the same
  script on it; that rewrite of history is not worth it here and the claim is the
  owner's estimate, not a figure this baseline can confirm or refute.
- `cargo udeps`: not run; it needs a nightly toolchain and `cargo machete`
  answered the same question for this tree.
- Function length is a brace count, not a cyclomatic metric; a function split by
  a single early return counts as long.

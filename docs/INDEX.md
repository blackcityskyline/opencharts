# Documentation map (one page)

Updated 2026-12-11. Read this first; everything else is linked from here.

## Which file is for what

| File | For whom | What it holds |
|---|---|---|
| `README.md` | everyone | what the fork is, status table, short roadmap, ideas |
| `docs/ROADMAP.md` | the agent | the executable steps, numbered, one commit each |
| `docs/PRODUCT_ROADMAP.md` | the owner (Russian) | the map of months ahead, milestone M1, open questions |
| `docs/PIPELINE.md` | agent and planner | the working rules (tests first, no secrets, no history rewrite) |
| `docs/STUDIES.md` | planner, agent | method and twelve study sheets for situation statistics |
| `docs/RESEARCH_BIASMACHINE.md` | planner, agent | analysis of a third-party research product (reference only, see PIPELINE rule) |
| `docs/TRADE_TOOL.md`, `JOURNAL.md`, `PLATFORMS.md`, `CTRADER.md`, `INDICATOR_SDK.md`, `EXTENSIBILITY.md` | agent | design of one area each |
| `docs/BACKEND.md`, `OPERATIONS.md`, `SECURITY_MODEL.md` | owner, agent | what runs on the box, how to operate it, what protects money |
| `docs/PROXY.md` | owner | outbound proxies: profiles, routing, a worked example, what is logged |
| `docs/REGRESSIONS.md` | agent | every fixed defect and the test that pins it (checked by CI) |
| `docs/diagnostics/` | planner | the agent's reports with numbers |

## ROADMAP sections in plain words

| Sections | Topic | State |
|---|---|---|
| 30, 34–48 | indicator SDK, quick wins, sizing and trade manager, brokers on paper, secrets and PIN, sessions and archive, journal, calendar, OpenAPI, stats query, MCP (read only) | done |
| 49, 50.1–50.7 | read/write database pools, stats speed, sources and keys in the UI | done |
| 31 | cTrader data feed | done (2026-12-11) |
| 50.8, 50.9 | broker-neutral names, symbol list per source | queued |
| 52 | Paper Lab: unlimited simulated accounts | next |
| 51 | full MCP architecture, agent trading modes, harness snippets | next |
| 53 | backups (laptop pulls over ssh), heartbeat | next, early |
| 55 | licence attribution in About | next, small |
| 54 | test round 1 (regression ledger, browser e2e, contracts, property tests) | after 52, 51 |
| 56 | backtest: stepping, cost profiles, runner, experiment records, robustness | then |
| 58, 59, 60 | candle anatomy and news statistics; studies engine; sweep scenarios with live overlay and forward scoring | then |
| 61 | UI pass: tokens and neutral theme, hideable panels, size floor, trade hotkeys (M1), then layouts, tiling, themes, key mode | written, 61.1-61.5 belong to M1 |
| 63 | data providers: Hyperliquid, Lighter, Exness (own account), US stock data decision | written, after the spike 63.1 |
| 64 | AI and MCP additions: chart state for agents, playbook, accepted not filled, quotas, safe writes, alert previews | written, extends 51 |
| 65 | historical data contour: Dukascopy and Databento imports, history store, instrument mapping, an honest seam, quality report | written, starts with the spike 65.1 |
| 66 | outbound proxy support: profiles, one connection factory, tunnelled cTrader, failure policy | written, early (after 53, before 63) |
| 62 | automations: rules (trigger, conditions, actions), dry run first, runtime, API and MCP, simulation | written, after M1 |
| 57 | real cTrader orders, reconciliation, copy, exposure | after milestone M1 |
| design | `docs/design/STRATEGY_API.md`: binding design of the strategy API (56.5) | written 2026-12-13 |
| design | `docs/design/WORKSPACE.md`: modes (Trading, Lab, Journal, Settings), linkable objects, Journal vision (not binding) | written 2026-12-14 |
| design | `docs/design/ACCOUNTS.md`: accounts and synced settings, binding for 69.x | written 2026-12-14 |
| design | `docs/design/BROKER_GATEWAY.md`: one gateway protocol so the backend is ready for MT5 whatever hosts the terminal, binding for 72.x | written 2026-12-18 |
| design | `docs/design/COPY_TRADING.md`: copy groups over broker adapters, binding for 57.5 | written 2026-12-18 |
| record | `docs/PROVIDERS.md`: what is built and the full planned set of data providers and platforms | written 2026-12-18 |
| test round | `docs/TEST_ROUND_DATA_SOURCES.md`: the owner's manual check of source management | written 2026-12-18 |
| handoff | `docs/PLANNER_HANDOFF.md`: how a fresh planner session continues | written 2026-12-16 |
| 67 | crate boundaries: guard, inventory, batches of moves into `oc-core` | written, after 56.12, before section 57+ |
| 68 | repository hygiene: remove infrastructure identifiers from the tree, CI guard | written, do right after 67.1 |
| 69 | accounts and synced settings: users, scoping, settings store, sync, account screen | written, after 61.8 (69.10 blocked on owner) |
| 70 | shrink and sweep: baseline, rules against growth, module-by-module review of written code, CI ratchet | written, **first in the queue** |
| 71 | bug intake through GitHub issues: form, labels, intake guard, agent rules | written, small, can go early |

## Milestone M1 ("Lab")

Chart tools without bugs; data providers set up in the UI; a full backtest mode with AI; working MCP and API;
trade logging and archiving of demo and paper accounts; notifications; fast trade management with hotkeys;
backups and the first test round. Real trading, prop-firm rule monitoring and the owner's own strategy detectors come after.

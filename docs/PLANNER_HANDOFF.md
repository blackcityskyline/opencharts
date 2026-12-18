# Planner handoff (2026-12-16)

For a fresh planning session. The planner does not write product code. The planner turns the owner's dialogue into
`docs/ROADMAP.md` steps and design docs on stacked `plan/*` branches, reviews the coding agent's reports against the
code, and writes the next prompt for the agent. The owner relays reports and prompts between the two. The planner cannot
be triggered automatically.

## Read first

`docs/PIPELINE.md` (rules of the agent), `docs/ARCHITECTURE.md` ("Crate boundaries"), `docs/ROADMAP.md` (sections 56 to 70),
`docs/INDEX.md`, `docs/design/STRATEGY_API.md`, `docs/design/ACCOUNTS.md`, `docs/design/WORKSPACE.md` (vision only).

## Where things are

- Product: a minimalist trading terminal, a fork of OpenCharts, Rust backend `ocd` with `oc-core`, TypeScript frontend.
- `main` holds the agent's work. The planner's work lives on stacked `plan/*` branches; the last is `plan/section-67`
  (sections 60 to 70, designs, INDEX). The agent merges that branch at the start of each block.
- Reports from the agent are checked by `git fetch`, `git log origin/main`, and reading the code of the steps. A report is not
  evidence until the commits exist on `origin/main`.

## Owner decisions that bind

- Milestone M1 "Laboratory": chart tools without bugs; data providers from the UI; full backtest with AI; working MCP and API;
  trade logging and archive of demo and paper accounts; notifications; fast trade management by hotkeys; backups; one test round.
  Real trading, prop-firm rule monitoring and his own strategy detectors come after M1.
- OANDA and Pepperstone are data feeds only. Trading goes through cTrader on prop accounts; MT5 later; no live account before 57.7.
- Copying trades must always work; a prop firm's rules never block it, at most a warning.
- Top-level modes: Trading, Lab, Journal, Settings. Trading and Lab first; Journal formalised later (`WORKSPACE.md`).
- Accounts: one owner now, schema ready for many, password plus a PIN for money (`ACCOUNTS.md`). Multi-user (69.10) is blocked.
- History data: Databento one-off bulk download for backtests only (postponed, needs a card), Dukascopy free history, kept
  apart from live feeds; futures are not interchangeable with CFDs.
- Features before UI polish; vim-style keyboard mode last; themes wait for the owner's final list (61.9).
- Section 70 (shrink and sweep) is first in the queue: baseline, rules against growth, an independent review of all written
  code by batch, CI ratchet. Until the money batches (70.4, 70.5) pass, no module with money is considered reviewed and no
  live account or live key is connected.

## Security rules (never relax)

- Secrets (broker passwords, tokens, API keys, vendor credentials, proxy credentials) never in the repository, logs, fixtures or
  reports. Infrastructure identifiers (addresses, logins, ids) stay out of the public tree (68.1 guard).
- Never copy text or code from proprietary third-party skills; never decompile `.ex5`.
- Data, numbers or tables from a vendor's paid area never enter the repository. Public pages may be read slowly, without login,
  at least 10 s between requests, stop on 403 or 429. The planner does not help create trial accounts to extract paid data.
- AI and MCP tokens get no `trade` scope by default. Money commands go through the gate of 51.9 (scope, mode, per-account
  switch, PIN). The history of `main` is never rewritten.

## How to accept an agent report

1. `git fetch`, check every commit hash on `origin/main`. Not pushed means not accepted.
2. Spot-check the code of the money, security and data-loss steps: read the diff, not the summary.
3. Look for tests that cannot fail, duplicated logic, silent fallbacks and "NOT MEASURED" claims that hide work.
4. The report must carry, per step: verbatim step title, hash, numbers or NOT MEASURED, the line "Reviewer: ran / not ran"
   with findings, the final gate, flaky tests as a list, what was skipped and why, and the `git log origin/main` tail.
5. Findings become the next step on a plan branch, with a failing test first. Do not fix product code in the planner's session.

## Prompt to the agent

Each block prompt starts with: follow `PIPELINE.md`; `git fetch` and merge `origin/plan/section-67`; grep current `main` before each
step and do only what is missing; the list of steps in order; an explicit list of what NOT to start; report format as above;
`git push origin main` and `git log origin/main --oneline -8` at the end. Backup before any deploy that carries a migration is the
owner's step.

## State at handoff (updated 2026-12-18, morning)

- `main` at 376edc9 (plus the ticks of 0fb7e7c). The agent finished 70.16 to 70.22 and 71.1 to 71.3; the planner checked the
  hashes on `origin/main` and read the diffs of 70.16 to 70.21. The gate was not rerun by the planner.
- The plan branch `plan/section-70-fixes` is ahead of `main` by the planner's later work and must be merged by the agent at the
  start of its next block: section 72 (broker gateway, cTrader first), section 73 (indicator studio), step 70.23 (leftovers of
  70.20), `docs/design/BROKER_GATEWAY.md`, `docs/design/COPY_TRADING.md`, `docs/PROVIDERS.md` (what is built and the full planned
  set of providers) and `docs/TEST_ROUND_DATA_SOURCES.md` (the owner's manual check of source management).
- Found by the planner and not by the agent's reviewers: the journal partial-exit value (70.19, fixed), converter freshness
  (70.20, fixed), the `pick_account` fallback (70.21, fixed), the draft risk currency and the freshness limit setting (70.23,
  open), `CtraderBroker` not reachable from the trading routes (72.1, open), an in-page `new Function` for edited indicator source
  (73.5, open).
- Open next, in the order the planner suggests: 70.23, 73.5, 73.1, 73.2, 72.1, 72.2, then the rest of the sweep 70.8 to 70.15.
  Not started and not to be started by the agent before the planner says so: 57.4 and later, 61.9, 67.4, 67.5, 58 to 60, 62 to
  65.2 and later, 69.10, 71.4.
- Planner review still owed: the last 50 commits were read only in part. Read: the small fix commits (40809a6, d4c0e2a, f5e4d00,
  524d717, e060380, 254e80f, 2ea47e0, af7d647, 9f7b149, 7a157a5). Not read: f03fcb6 (cTrader orders), d1b5a8c (reconcile),
  47c6617 (user scoping), faddecf and c9cdf9f (secret rekey), the frontend commits 3a8fae9 to c5d0494.
- Owner decisions still open: trusted TLS, the final 15 themes (61.9), the Databento key and card, archive depth, the six Journal
  questions in `WORKSPACE.md`, multi-user (69.10), the `admin` token scope, the MT5 terminal host (72.4), the Dukascopy and
  Databento terms (`PROVIDERS.md` section 5).
- Owner's priorities (2026-12-18): cTrader first, the other platforms after; MT5 prepared in the architecture through one gateway
  protocol, the terminal host is a setting; the current build focus is chart tools (indicator studio included), paper trading,
  journaling and the lab core; CME futures later.
- Agent: DeepSeek V4.1 Flash (versions 1017 and 1214, by usage limit). It now keeps the red test in its own commit and reports every
  step; keep asking for both in the prompt.
- Test round (owner's manual check, the planner writes the checklist): `TEST_ROUND_DATA_SOURCES.md` is the first; next layouts and
  drawings across cells, settings across devices, login and the PIN, a paper account from open to archive, one demo order from the
  terminal to cTrader (after 72.1; it also shows whether cTrader sends zero commission and swap or leaves the fields out, see 70.17),
  one issue through the bug form.

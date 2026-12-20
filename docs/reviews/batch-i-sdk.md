# Sweep batch I — SDK and tooling (70.12, by 70.3)

Reviewer: three independent read-only subagents that did not write the code,
one per group: (A) `src/sdk/`, its host protocol and `Worker`, tests under
`src/__tests__/sdk-*` and `strategy-*`; (B) `scripts/` and
`server/fixtures/`; (C) `.github/workflows/`, `deploy/` and repository
configuration. Each was asked the five questions of 70.3(a). Every fixed bug
was re-checked against the source and got a red test in its own commit before
a separate fix commit.

## Lines

| Batch scope | Production | Tests |
|---|---|---|
| before | 115 files / 55 843 | 12 files / 1 781 |
| after | 115 files / 56 161 (+318) | 12 files / 2 316 (+535) |

Production covers `src/sdk/`, `scripts/` (except `scripts/fixtures/`),
`deploy/` configuration, `.github/workflows/`, `.github/ISSUE_TEMPLATE/`,
`.github/labels.yml`, `.github/dependabot.yml`, `server/fixtures/` and the
generated `server/assets/strategy-host.js`; markdown and test fixtures are
excluded. Tests cover the 12 changed files under `src/__tests__/` and
`src/hyperliquid/__tests__/builderScripts.test.ts`. Docs: this file and the
roadmap tick.

Commits: every red test and fix is paired below; cleanup is
`fcfd106 refactor: sweep I` with before/after lines per file:

| Cleanup file | Before | After |
|---|---|---|
| `.github/ISSUE_TEMPLATE/bug.yml` | 74 | 74 |
| `.github/ISSUE_TEMPLATE/config.yml` | 8 | 8 |
| `.github/labels.yml` | 11 | 12 |
| `deploy/README.md` | 65 | 69 |
| `scripts/check-outbound.mjs` | 76 | 80 |
| `scripts/hl-testnet-verify.mts` | 1 032 | 1 026 |
| `src/sdk/strategy/run.ts` | 1 388 | 1 378 |

The cleanup removes unused `touchedCoins`, replaces the duplicate
`lotDecimals` with `stepDecimals` from `src/lib/sizing.ts`, corrects the
`check-outbound` message for `reqwest::get`, points issue templates at the
fork, adds the `enhancement` label and brings the deploy README in line with
the ocd-backed build. No test was removed or weakened.

## Bug fixes (red test first, fix second)

| Red test | Fix | Bug |
|---|---|---|
| `eb68166` | `d3f2935` | Builder reconcile/claim coerced malformed reward amounts to `NaN`, so drift and unclaimed checks passed and a live claim could be sent. |
| `1947a98` | `49606a0` | Missing token roots, impossible capture dates, malformed regression rows and paths with spaces let the hygiene gates report success; fixture evaluation ignored its supplied root. |
| `55b63f6` | `a2bbd21` | Smoke put the password and session cookie on child argv, accepted any kv broadcast for the key, and passed lockout when the IP was already 429. |
| `9df66e8` | `e1a610c` | A bracket stop gapped through filled at the unreachable stop price instead of the worse of open and stop. |
| `27703a6` (+ fixture `e12965d`) | `2455f35` | Non-finite prices, stops, takes, modifies and break-even offsets were accepted; margin check failed open on non-finite required/free values. |
| `a28ee6e` | `4dc5d52` | `c.spec` was the live config object, so a script could mutate `contractSize`, `lotStep` or tick size for validation, sizing and P&L. |
| `759be57` | `13a1e80` | `c.series(...)` proxy exposed the backing `values` array; `.push`/`.truncate` mutated host history and prices. |
| `e35ee0c` | `ea2e880` | `plot`, `log` and `mark` never called `guard()`, so tight loops that emitted nothing bypassed the step time budget. |
| `92f3df6` | `00f635b` | `onOrderEvent` ran before the current step's series, timeframes, TA and call count were staged, reading previous-step data. |
| `53e9c98` | `0bac94c` | An unknown declared timeframe threw out of `runStrategy` instead of returning a compile report; stepper construction sat outside the report guard. |
| `a23641f` | `ed64549` | A deadline expiry in `Runner.startBar()` threw out of `run()` instead of returning a `limit` result with the partial snapshot. |
| `8ca9d91` | `24b7bc5` | Rewinding to shorter history cleared only base series and plots; TA, vars, HTF views, drawings, alerts and warnings survived. |
| `29bf52c` | `62595d4` | Setup received raw `createTa` and `Derived.step` did not check fuel; setup `LimitError` was classified as `runtime`. |
| `6e56b4b` | `7ba3803` | `hline` had no 1000-line cap and forming-bar hlines survived rollback. |
| `a32806a` | `f381aac` | `isScriptResult` accepted uncapped logs/warnings, extra plot keys, missing or non-finite plot values, shapeless drawings/alerts and unknown error kinds. |
| `50e26ef` | `085cd6e` | Scalar TA sources returned revision `0` forever, so `c.ta.sma(5, 3)` never warmed past NaN. |
| `c9d0967` | `2a21937` | `check:generated` spawned the fixture writer, rewriting `cases.json` (and restoring it) even when bytes were unchanged. |
| `30d15ae` | `365a0c5` | Venue fixture age check omitted `archive/`, `calendar/` and `sdk/` captures. |
| `c37d09d` | `c4e80ad`, `dd97ab0` | Nginx omitted CSP `frame-ancestors`, `X-Frame-Options`, HSTS, `Referrer-Policy`, `Permissions-Policy`, COOP and `nosniff`; the follow-up keeps `SANDBOX_CSP` verbatim and adds `frame-ancestors 'self'` separately. |
| `b7709aa` | `9edd184` | Workflows persisted the checkout token before `npm ci`; CI omitted `check:generated`, `check:tokens` and the deployed `VITE_ADAPTER=oanda VITE_OCD=1` build; upstream demo workflow still ran on push. |
| `a5c0b67` | `fbb0638` | Workflows used mutable major-version action tags; all actions are pinned to commit SHAs with the tag in a comment. |
| — | `3b6f77d`, `ecda86e` | Refresh the committed `server/assets/strategy-host.js` after SDK/cleanup edits so `check:generated` stays green. |
| — | `5b01e8b` | New tests read cwd through a typed runtime handle because Node builtins are untyped in the app tsconfig. |

## Findings

| # | file:line | kind | severity | finding | action |
|---|---|---|---|---|---|
| 1 | `src/sdk/strategy/run.ts:585-589` | money | major | Bracket stop gapped through booked the stop price instead of the worse of open and stop. | **fixed** `e1a610c` |
| 2 | `src/sdk/strategy/run.ts:820-873,1201-1213` | validation | major | Non-finite order/modify/break-even fields accepted; `validate()` returned null on non-finite required margin; `free` NaN compare failed open. | **fixed** `2455f35` |
| 3 | `src/sdk/strategy/run.ts:1037` | security | major | `context.spec` was live `config.spec`; scripts could change contract size, lot step and tick size. | **fixed** `4dc5d52` |
| 4 | `src/sdk/strategy/run.ts:971-987` | security | major | Read-only series proxy leaked the backing array through `.values`; push/truncate corrupted host data. | **fixed** `13a1e80` |
| 5 | `src/sdk/strategy/run.ts:1078-1081,1247-1253` | resource | major | `plot`, `log` and `mark` omitted the step guard; loops bypassed the budget. | **fixed** `ea2e880` |
| 6 | `src/sdk/strategy/run.ts:780-812,1271-1283` | data-bug | major | `onOrderEvent` saw previous-step price, bars, forming data and indicator column. | **fixed** `00f635b` |
| 7 | `src/sdk/strategy/load.ts:43-50`, `src/sdk/strategy/run.ts:717-721,1256-1334` | error-contract | major | Unknown timeframe threw before the report guard; steppers built outside try. | **fixed** `0bac94c` |
| 8 | `src/sdk/runtime.ts:629-641,656-657` | error-contract | major | `startBar` `LimitError` escaped `run()` as an exception, losing the snapshot classification. | **fixed** `ed64549` |
| 9 | `src/sdk/runtime.ts:645-654` | data-bug | major | History rewind left TA, vars, HTF state, drawings, alerts, warnings and setup state stale. | **fixed** `24b7bc5` |
| 10 | `src/sdk/runtime.ts:577,773-776,822-843,919-925` | resource | major | Setup raw TA factory and `Derived.step` bypassed fuel checks; setup `LimitError` reported as runtime. | **fixed** `62595d4` |
| 11 | `src/sdk/runtime.ts:853-858`, `src/sdk/host/protocol.ts:127` | limit-rollback | major | `hline` exceeded protocol's 1000 cap and forming-bar lines survived rollback. | **fixed** `7ba3803` |
| 12 | `src/sdk/host/protocol.ts:74-89,112-138` | security | major | `isScriptResult` accepted uncapped or malformed arrays, extra plots, missing/non-finite points, shapeless drawings and alert objects. | **fixed** `f381aac` |
| 13 | `src/sdk/ta.ts:57-78` | data-bug | minor | Scalar source `revisionOf` returned 0 every bar; indicators over number sources never warmed. | **fixed** `085cd6e` |
| 14 | `src/sdk/strategy/run.ts:106-122` | duplicated | minor | `lotDecimals` duplicated `stepDecimals` in `src/lib/sizing.ts`. | **fixed** `fcfd106` |
| 15 | `src/sdk/strategy/types.ts:184`, `src/sdk/strategy/run.ts:287` | dead | minor | `StrategyLimits.maxOpenPositions` declared but unused; `openPositions()` unused; no refusal rule for it. | **kept** — no documented SDK semantics or refusal rule; adding one changes the public contract |
| 16 | `src/sdk/{runtime,host/protocol,host/worker,host/client,strategy/load}.ts` | duplicated | nit | Small `isRecord` predicate copied in five SDK files. | **kept** — three-line local helper; a shared module crosses host/worker boundaries |
| 17 | `src/sdk/host/client.ts:103-124` | resource | minor | Failed open leaves a ready-message listener attached when the timer rejects. | **kept** — one listener per failed open on a view that is discarded with the page; no run path depends on it |
| 18 | `src/sdk/host/worker.ts:80-88` | data-bug | nit | `self` is referenced before the `typeof self` guard. | **kept** — module is only bundled as a Worker IIFE and imported under jsdom/worker where `self` exists |
| 19 | `src/sdk/var.ts:26-32` | data-bug | minor | `commit()` stores the same object reference, so in-place mutation leaks across rollback. | **kept** — intended for state values; deep cloning would change identity and cost for every var |
| 20 | `src/sdk/series.ts:22-24` | dead | nit | Redundant `index < values.length` check after `index >= 0`. | **kept** — harmless defensive read, deletion is noise |
| 21 | `src/sdk/strategy/run.ts:363-368,558-559` | dead | nit | `PaperPort.open()` never returns null but callers branch on it. | **kept** — defensive branch at a narrow port seam |
| 22 | `src/__tests__/sdk-runtime.test.ts:117-130` | weak-test | minor | Some SDK edge assertions are weak or duplicated. | **kept** — deferred to the 70.13 test sweep |
| 23 | `scripts/builder/{lib,claim,reconcile}.ts` | money | major | Builder reconcile/claim coerced malformed rewards to NaN and could send a live claim. | **fixed** `d3f2935` |
| 24 | `scripts/check-{tokens,identifiers,regressions,venue-fixtures}.mjs` | validation | major | Hygiene gates failed open on missing roots, impossible dates, malformed ledger rows and spaced CLI paths. | **fixed** `49606a0` |
| 25 | `scripts/smoke.sh` | security | major | Password and cookie were on child argv; kv and lockout checks accepted false positives. | **fixed** `a2bbd21` |
| 26 | `scripts/check-generated.mjs:43-58`, `scripts/gen-indicator-fixtures.mjs` | data-bug | minor | `check:generated` rewrote the fixture file while checking it. | **fixed** `2a21937` |
| 27 | `scripts/free-disk.sh:45-80` | race | minor | `pgrep` guard runs before `du`/`rm`, so a compile can start between check and removal. | **kept** — hourly local timer, owner-only maintenance script; fix needs a lock shared with cargo |
| 28 | `scripts/check-outbound.mjs:25-35` | diagnostic | nit | `reqwest::get` reported as a websocket dial. | **fixed** `fcfd106` |
| 29 | `scripts/check-venue-fixtures.mjs:38-49` | data-bug | minor | Age check omitted `archive/`, `calendar/` and `sdk/` captures. | **fixed** `365a0c5` |
| 30 | `server/fixtures/` | security | minor | Checked fixtures for real secrets. | **none** — only synthetic/practice data and a test-only VAPID key |
| 31 | `scripts/agent-loop/loop.sh` | validation | minor | Loop gate is narrower than CI and ignores push failure before deleting a branch. | **kept** — forbidden path; recorded for owner, not edited |
| 32 | `deploy/nginx.conf:44-165` | security | major | Nginx omitted CSP `frame-ancestors`, `X-Frame-Options`, HSTS, `Referrer-Policy`, `Permissions-Policy`, COOP and `nosniff`, and overwrote inherited headers in child locations. | **fixed** `c4e80ad` + `dd97ab0` |
| 33 | `.github/workflows/*.yml` | security | major | Checkout persisted `GITHUB_TOKEN` into `.git/config` before `npm ci`, including write-token deploy and package jobs. | **fixed** `9edd184` |
| 34 | `.github/workflows/ci.yml` | validation | major | CI omitted `check:generated`, `check:tokens` and the deployed `VITE_ADAPTER=oanda VITE_OCD=1` build. | **fixed** `9edd184` |
| 35 | `.github/workflows/deploy-demo.yml:1-9` | security | major | Upstream Pages demo workflow was still triggered on push with `pages: write` and `id-token: write`. | **fixed** `9edd184` |
| 36 | `.github/workflows/*.yml` | security | major | Action references used mutable major-version tags. | **fixed** `fbb0638` |
| 37 | `deploy/README.md` | docs | minor | README described the old static image, fast-forward pulls, browser OANDA secrets and adapter swap. | **fixed** `fcfd106` |
| 38 | `.github/ISSUE_TEMPLATE/{config,bug}.yml` | docs | minor | Issue templates pointed at upstream's discussions and security advisory URLs. | **fixed** `fcfd106` |
| 39 | `.github/labels.yml` | config | minor | Feature template used `enhancement`, which the label sync did not define. | **fixed** `fcfd106` |

Counts by primary kind: security 11 (9 fixed, 1 verified no issue, 1 kept),
data-bug 8 (5 fixed, 3 kept), validation 4 (3 fixed, 1 kept), money 2 (2
fixed), error-contract 2 (2 fixed), resource 3 (2 fixed, 1 kept), duplicated
2 (1 fixed, 1 kept), dead 3 (all kept), race 1 (kept), docs 2 (2 fixed),
config 1 (fixed), diagnostic 1 (fixed), limit-rollback 1 (fixed),
weak-test 1 (kept). By severity: major 20 (all fixed), minor 16 (10 fixed,
6 kept), nit 5 (1 fixed, 4 kept).

All major findings were fixed; no major was kept or downgraded. Kept items are
minor/nit and each row states why; the one forbidden-path item is left for the
owner.

## Deliberately kept / open

- The `scripts/agent-loop/loop.sh` gate is narrower than CI and ignores a push
  failure before deleting a branch. It is on the pipeline's forbidden list, so
  it is recorded here and not edited.
- `free-disk.sh` retains its check/remove race; a shared lock with cargo would
  be needed to close it, well beyond the local hourly cleanup script.
- The remaining SDK minors/nits in rows 15-22 and 27 do not affect money,
  security or foreign data; their reasons are in the table. Weak SDK test
  assertions go to 70.13.

## Budget

The roadmap step names whole directories (`src/sdk/`, `scripts/`,
`server/fixtures/`, CI files, `deploy/`) totalling 55 843 production lines
before the sweep, far above the 1 500-line batch budget. Net production change
is +318 lines (mostly fail-closed validation and protocol shape checks), tests
+535 lines, and the cleanup commit removes 12 production code lines.
Splitting would break the roadmap's batch boundary.

## Gate

Targeted Vitest suites, `npm run typecheck`, `check:generated`,
`check:fixtures`, `check:regressions`, `check:tokens`, `check:identifiers` ran
during the fixes; the full gate is in the step report.

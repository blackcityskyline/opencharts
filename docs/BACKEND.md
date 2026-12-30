# Backend — `ocd`

Design reference for the fork's server. `docs/ROADMAP.md` (sections 17+) turns
it into commit-sized steps; this file is what those steps point at. Change the
design here first, then the steps.

## Why a server

The terminal is a static bundle: everything runs in the tab. That gives three
gaps the owner needs closed:

1. **Sync.** Drawings, indicator sets, templates, favourites and preferences
   live in one browser's `localStorage`. A zone drawn on the desktop does not
   exist on the phone.
2. **Alerts while closed.** `line-alerts.ts` and indicator alerts only fire in
   an open tab.
3. **Notifications.** Nothing reaches the owner when every device is closed.

A fourth gain comes free: the OANDA practice token is baked into the public
bundle today (`VITE_OANDA_TOKEN`). Once the server talks to OANDA, the token
leaves the client.

## Constraints

- The host is a 1.6 GB AMD E1 box shared with other services. It **never
  compiles**: CI builds a static `x86_64-unknown-linux-musl` binary and a
  `scratch`-based image; the box pulls and runs it. Target RSS under 50 MB.
- Single user. No accounts, no multi-tenancy, no horizontal scaling.
- LAN plus remote access over ZeroTier (already set up on the box). No public
  exposure, and auth even inside the overlay.
- The self-signed certificate is not trusted by phones, so service workers and
  Web Push do not work until that is fixed. Telegram is the first channel, Web
  Push the second (see Remote access).
- The adapter contract (`src/adapter/types.ts`) stays the boundary. The
  terminal must not learn about `ocd`; it gets a `MarketDataSource` and a
  `StorageDriver` like any other adapter.

## Shape

```
browser (any device)                       box ($OCD_HOST)
┌──────────────────────────┐   HTTPS    ┌──────────────────────────────────┐
│ terminal (static bundle) │──/api/────▶│ nginx ──▶ ocd (axum, :8787)       │
│  ocd adapter:            │──/ws ─────▶│            ├─ kv store (SQLite)   │
│   MarketDataSource       │            │            ├─ OANDA client ──────────▶ OANDA v20
│   StorageDriver          │            │            ├─ candle store        │
└──────────────────────────┘            │            ├─ alert engine        │
                                        │            └─ notifier ──────────────▶ Telegram
                                        └──────────────────────────────────┘
```

### Repository layout

```
server/
  Cargo.toml              # workspace
  crates/
    oc-core/              # pure logic: no I/O, no tokio, builds for wasm32 too
    ocd/                  # the binary: http, ws, sqlite, oanda, notifier
  fixtures/               # JSON golden cases shared with the TS tests
deploy/                   # compose gains the `api` service; nginx gains /api and /ws
```

`oc-core` holds every algorithm that must agree with the browser: line price
at time, crossing detection, interval maths, and later FVG / fractal
detection. Agreement is enforced by **shared fixtures**: a JSON file of inputs
and expected outputs that both `vitest` and `cargo test` read. A TS change that
alters behaviour must update the fixture, and the Rust test then fails until
the port follows.

The venue fixtures (`binance-*.json`, `bybit-*.json`, `oanda*.json`,
`ctrader/*.json`) are recorded real replies, replayed by the parser and router
tests; `tests/venue_contracts.rs` adds the failure paths the happy replays
cannot show (malformed frame, rate-limit reply, cTrader rate limit versus an
expired token). `server/fixtures/venues.json` holds each file's capture date
and `npm run check:fixtures` lists them, warning in CI — never failing — once a
fixture is older than 90 days. Re-record the reply and bump the date.

The **stepping engine** (56.3) is `oc_core::stepper`, mirrored by
`src/lib/stepper.ts` and pinned by `server/fixtures/stepper/cases.json`. It
builds a chart timeframe from the steps pushed so far (M1 steps into an M5
bar; a tick feed is aggregated to one-second steps by the caller), closes a bar
only when a step from a later bucket arrives (`closed().last()` is the bar that
just closed), and refuses a chart that is not a multiple of the step and a step
off its own grid. Buckets follow the symbol's anchor (56.4a): `calendar_day`
opens at 17:00 America/New_York, `futures_day` at 18:00 America/New_York and
`utc_day` at UTC midnight, with H4/H12 offsets from that open, Sunday-open
weeks and calendar-month buckets; intraday bars up to one hour stay on the UTC
epoch grid. The anchor comes from the symbol's spec and may be overridden per
run. Steps are epoch seconds: a millisecond timestamp is refused rather than
silently bucketing one bar per step.

When one step touches both a stop and a target, `resolve_step` settles it with
`worst_case` (the caller passes it as the default), `best_case`, or `finer`
(that step's next finer data, fetched on demand). `finer` with nothing to read,
or with data that never touches a level the step claims, falls back to
`worst_case` with `partial: true`; finer bars outside the step's window or out
of order are a refusal. Replay UI, backtests and strategies all move through
this one engine.

Session replay is built on it (56.4): `src/pages/trading/replay-chart.ts` pushes
the session's 1-minute bars up to the cursor into a `Stepper` and returns
`closed() + forming()`, so the forming candle on the chart is the engine's and
a closed candle never changes. The transport's **Step** ladder is the source
step (M1) and coarser whole-minute intervals; tick is listed as unavailable
because a session is one-minute history. One Forward click advances one step,
the scrubber seeks to a step, and auto-play pays out whole steps only at a
pace of 0.5x–100x (0.5x = two real seconds per step, 100x = ten milliseconds),
carrying the remainder so a pace change never jumps the cursor over a bar.

### The backtest runner (56.7)

`/api/backtest/jobs` queues a strategy source plus the engine's config JSON.
One job runs at a time, the rest wait in submit order, and a job whose data does
not fit the cap is refused by `POST` before it takes the single slot
(`job_too_large`): the estimate is `steps × 1 800 B + source + config`, checked
against `OCD_BACKTEST_MEMORY_MB` (default 192 MB). The same number is the
QuickJS heap limit, so raising the variable raises both. `DELETE` drops a queued
job and stops a running one at its next progress tick; `GET` returns state,
progress and, when finished, the full strategy report, while `GET /backtest/jobs`
lists jobs without their reports and keeps the last 50 finished ones.

The evaluation is the browser's own bundle, not a port: `ocd` `eval`s
`server/assets/strategy-host.js` (generated by `scripts/bundle-strategy-host.mjs`
from `src/sdk/strategy/`, committed because the Rust build has no npm) in
QuickJS and exchanges two strings, a progress callback and a cancel poll.
`npm run check:generated` fails when either the bundle or the indicator fixture
no longer matches its generator. The strategy's own step loop is the chunk —
`runStrategy` calls back every 500 steps and checks the cancel flag there — so a
cancel lands inside a chunk; the box pins `every`, the run's memory/state/log
ceilings and a 30-minute deadline, so a posted config cannot disarm them. A
QuickJS interrupt handler is the backstop for a loop that never calls back.

`oc_core::indicators` accelerates SMA, EMA, RSI, ATR, MACD, Bollinger,
Stochastic and VWAP, and `accelerator(id)` is a whitelist: an id without a case
in `server/fixtures/indicators/cases.json` is left to the strategy's own `c.ta`.
The fixture is generated from `src/lib/indicators.ts` by
`scripts/gen-indicator-fixtures.mjs` (flat open, zero-volume prefix and random
walk, so RSI 50, stochastic 50 and the VWAP fallback are pinned); the test
compares every value to `TOLERANCE = 1e-9`. A job's `config.indicators` is
prefilled through `IndicatorCache`, keyed by (indicator and its source, params,
symbol, range), and the host reads it with `c.indicator(name)`.

Measured on the developer box (i7-3537U, debug profile), a **full year of M1 =
370 000 steps**:

| | |
|---|---|
| all eight accelerators in Rust | **0.51 s** for 4 810 000 values |
| one SMA(20) computed by `c.ta` in the JS host | **84.1 s** |
| the same SMA(20) from the accelerator column | **79.9 s** (same value) |
| peak RSS, both passes in one process | **1 544 MB** (27 MB before) |

The accelerator is only ~5 % faster end to end, and that is the useful result:
the pass is dominated by the host pushing 370 000 steps through QuickJS, not by
the indicator, so Rust pays off for scans and reports over a cached column, not
for a whole strategy run. Two limits are real and are not hidden: a year of M1
travels as one 35 MB JSON document and peaks at 640 MB for a single pass — three
times the 192 MB cap, so it is refused at the default until the data is fed in
chunks; and the browser's per-run budgets (64 MB footprint, 50 ms per step) are
spent by ~250 000 steps or one GC pause, which the box overrides per run. A
year-long pass therefore needs `OCD_BACKTEST_MEMORY_MB` raised deliberately.
The route also raises axum's 2 MB body limit to 64 MB, and `deploy/nginx.conf`
raises `client_max_body_size` to match; a body over it is refused by nginx with
its own HTML 413, not by the API envelope. `/backtest` gets its own token scope
(`read` to look, `journal` to start or cancel) so the trading gate does not
apply: a backtest touches no account.

### Experiment records (56.8)

A finished run is written to `runs/<id>/run.json`, `runs/<id>/trades.json` and a
small `runs/<id>/summary.json` (the list's view) under `OCD_LAB_DIR`
(`/data/lab`), and the whole directory is a git repository: each write is a
commit, so a strategy edit is history and a run's exact source,
config and result hash can be read back forever. Strategies are files in
`strategies/<name>.js`; saving identical bytes does not commit. The record keeps
the submitted config verbatim, including its `steps` — that is what makes a
re-run reproduce the same numbers — which also means the repository grows by the
data of every run (`ponytail:` embed; archive references when runs get big).

`GET /api/backtest/runs` lists records newest first without their config,
`GET /api/backtest/runs/{id}` adds the config and the trade list,
`POST /api/backtest/runs/{id}/rerun` queues the recorded source and config
again, and `POST /api/backtest/runs/{id}/journal` copies its closed trades into
the journal with `source='backtest'` and `run_id` set; a second import is a
no-op through the `(account, external_ref)` index. `GET
/api/journal/trades?run=<id>` lists exactly those rows. `PUT`/`GET
/api/backtest/strategies/{name}` read and commit a strategy file. A cancelled
pass is not recorded: a partial result is not an experiment.

`GET /api/backtest/runs/{id}/report` is the report of 56.9: the stats engine
(`oc_core::journal_stats::summarize`) over the run's closed trades, so equity,
drawdown, expectancy, profit factor and win rate are the journal's numbers, not
a second implementation; the same call returns the trades grouped by session
(the 38.x table, UTC), hour and weekday, and the trade list with MAE/MFE as the
port measured them. Net charges both deals of a slice: the entry commission and
the exit commission, the same round turn the port takes off its balance. R is
that net over the money the strategy's entry stop put at risk; a slice without a
stop has no R, and the report says so instead of printing a zero. The panel's **Show on chart** draws the run's entry
and exit markers on the chart of the same symbol (nearby bars only — a run may
cover a range the chart has not loaded), and **Step** pans to one trade at a
time.

Robustness (56.10). `POST /api/backtest/split` cuts a step list into tuning
and holdout halves by a share (default 0.2); the holdout leaves the server only
when this call asks for it. `POST /api/backtest/holdout` queues the test steps
as their own job with `holdout: true`. A sweep (`POST /api/backtest/sweeps`) is
one queued job per parameter set, capped at 256, and the whole sweep must fit the
box's memory cap or it is refused before any job is queued; a refused submit
cancels the jobs already queued, so a sweep is all or nothing. Every job carries
`trials`, the number of parameter sets, and the record's report prints it. The
counter and the `holdout` marker are stripped before the result hash, so a sweep
trial and the same run submitted once hash alike. A tuning job whose config
already carries a `holdout` is refused, so parameter selection never sees the
test period; hiding it from a hand-built config is the caller's discipline.
`GET /api/backtest/windows?bars=&train=&test=` is walk-forward (train on a
window, test on the next, roll by the test length) as step indices; the list is
capped at 10 000 windows and the refusals are 400s, never an allocation.
`POST /api/backtest/runs/{id}/monte-carlo` reorders the recorded run's trades
with its seed (mixed, so neighbouring seeds differ) and returns the drawdown
range and the final-net figure (the order cannot change final equity); the same
seed always reproduces the same range, rounds are capped at 10 000, and a run
without closed trades is a 400.

The backtest surface is on MCP too (56.11): `backtest_run` queues a job
(`journal` scope, a write), `backtest_status` reads its progress and state
without the report, `backtest_report` is the same report route (its `id` is the
run id, the `run` field of a finished status), `experiments_list` is the run
list and `experiments_compare` returns two records with their reports but
without the data snapshot or the trade lists, which have their own routes. The
per-token quota, rate limit and audit of 51.5 apply unchanged; a `backtest_run`
audit row keeps the source size, the step count and the symbol instead of
copying the snapshot into the log. A tool call keeps axum's 2 MB body limit on
purpose: an agent queues a sample through `backtest_run`, a year of steps goes
to `POST /api/backtest/jobs`, which carries the 64 MB limit. The queue holds
32 jobs; the next submit is a 429 (`queue_full`) rather than a growing pile of
configs in RAM. `ocd-cli backtest run
<job.json> [--lab <dir>] [--out <engine-report.json>]` submits to the box's own
`backtest::Service` (same indicator prefill, same memory cap) and records
through `experiments::Store`, so a heavy sweep produces the same result hash and
repository; `--lab`/`OCD_LAB_DIR` is opt-in, and a run whose report is not `ok`
prints its answer and exits non-zero. The job file is the HTTP route's
`{source, config}` document, and its `config.steps` are the exported snapshot.

The repository is part of the backup snapshot: `backup create` packs `lab/`
(history included) into one `lab.tar` in the snapshot, the laptop's pull fetches
it like any other snapshot file, and a restore unpacks it under the data
directory. The tar needs the `tar` binary on the box and the laptop. `POST /backtest/jobs` and the runs routes share their token
scope — `read` to look, `journal` to write — and never the trading gate.

`oc-core/tests/properties.rs` adds the statements a table cannot: a size never
risks more than the budget, the manager never closes more than the position
holds, a stop only moves toward profit, and session windows advance across a
DST change. `proptest` is a dev-dependency of `oc-core` alone. The stop property
found a loosening BE move after a trailing stop had run past breakeven; the
manager now skips a BE move that does not improve the live stop.

### Stack

`axum`, `tokio`, `sqlx` (SQLite, migrations embedded), `reqwest` (rustls),
`serde`, `tracing`. Nothing else without a reason in the commit. MSRV: stable.

### Database

Logging is `RUST_LOG`, default `info`. The `tungstenite` crate prints every
WebSocket frame at TRACE, and the cTrader application-auth frame carries the
client secret, so `log_filter()` pins that crate to `info` even when the global
level is `trace`; the rest of the server keeps the requested level.

WAL, `synchronous=NORMAL`, `busy_timeout=5s`. Two pools: one writer
(`max_connections=1`) and four readers with `query_only=ON`, 2 MB of page cache
each and no mmap. Statistics, archive candles, journal list/stats, export and
the calendar range read from the read pool, so a year-long scan never queues a
kv write, a journal insert or an alert behind it (49.1). Statistics and export
run under a 30 s budget and answer `503 query_too_slow` past it.


### Configuration (env, read at start)

The environment is a **first-run seed** for credentials (50.4): the values
found at the first start are imported into source rows once, and from then on
the settings screen owns every key. The variables below still boot a fresh
database, and the ones that are not credentials (`OCD_BIND`, `OCD_DB`, …) keep
being read at every start.

| Var | Meaning |
|---|---|
| `OCD_BIND` | default `0.0.0.0:8787` |
| `OCD_DB` | SQLite path, default `/data/ocd.sqlite` |
| `OCD_PASSWORD` | login password; server refuses to start without it |
| `OCD_TRUSTED_PROXIES` | CIDR list whose `X-Real-IP` is honoured; default loopback + docker/private ranges |
| `OCD_OPEN_NETS` | CIDR list that needs no login; empty by default (29.3). Only private ranges the owner trusts, never `0.0.0.0/0` |
| `OCD_GATEWAY_PLAIN_NETS` | CIDR list whose hosts may receive a plaintext `ws://` gateway URL; empty by default (70.28). Used only by the gateway URL check, not login; loopback is always allowed and `wss://` needs neither |
| `OCD_OWNER` | the single user's name on source rows, default `owner` (50.7). One password, one owner; real users later are a login change |
| `OANDA_TOKEN`, `OANDA_ACCOUNT_ID`, `OANDA_ENV` | `practice` only; refuse `live` |
| `OCD_SYMBOLS` | symbols to stream 24/7 (OANDA form, `EUR_USD,XAU_USD,…`) |
| `OCD_CTRADER_CLIENT_ID`, `OCD_CTRADER_SECRET`, `OCD_CTRADER_ACCESS_TOKEN`, `OCD_CTRADER_REFRESH_TOKEN`, `OCD_CTRADER_ACCOUNT_LOGIN`, `OCD_CTRADER_ENV` | cTrader seed: the first start turns them into a `ctrader` source row, then the settings screen owns them (31.2, 50.4) |
| `OCD_CRYPTO_SYMBOLS` | crypto always-on set, terminal ids (`binance:BTCUSDT,bybit:BTCUSDT.P`); defaults to BTC, ETH and SOL on Binance and Bybit spot and perp (12 ids) |
| `OCD_CONVERSION_TTL_SECS` | quote age limit for a cross pair's converter before it is unpriced; default 120; the `oc_watch` settings row overrides it live (70.23) |
| `OCD_RECONCILE_SECS` | how often the venue is compared with the ledger; default 900, 0 turns it off (57.2) |
| `OCD_STUCK_ORDER_SECS` | how long a working order may sit before it is listed as stuck; default 3600 (57.2) |
| `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID` | notifier; absent = notifier off |
| `OCD_PUBLIC_URL` | base URL put in notification links |
| `VAPID_PRIVATE_KEY`, `VAPID_PUBLIC_KEY` | Web Push signing (PEM or base64url); absent = push off |
| `VAPID_SUBJECT` | VAPID contact, `mailto:`; default `mailto:ocd@localhost` |

## API

All under `/api`, JSON, cookie session after login. Errors are
`{ "error": { "code": "...", "message": "..." } }` with a real status code.

### Auth

- `POST /api/login {password}` → sets `ocd_session` (HttpOnly, Secure,
  SameSite=Lax, 30 days). Constant-time compare; 5 failures per minute per
  IP → 429.
- `POST /api/logout`. `GET /api/me` → 200 or 401. The body says how the request
  authenticated: `{"ok":true,"auth":"network","ip":"192.0.2.42"}` inside
  `OCD_OPEN_NETS`, `{"ok":true,"auth":"session"}` with a cookie.
- The account screen (69.9), session-only — a bearer token is refused with
  `403 session_required`. `GET /api/account` →
  `{name, user_id, sessions:[{id, created, expires, current}]}`, where `id` is a
  hash of the session token, so a listing never hands out a cookie.
  `DELETE /api/sessions/:id` ends that session at once (204; revoking the
  caller's own also clears the cookie; an unknown id is 404).
  `POST /api/account/password {currentPassword, newPassword}` checks the stored
  hash (never the env fallback), wants eight characters or more, and deletes
  every other session of the user. A wrong current password is
  `403 wrong_password`, never a `401` that would look like a lost session. `POST /api/journal/export` also writes the
  user's settings documents as `settings/<ns>.json`; the encrypted secrets live
  in another table and are never in a zip.

**Open networks (29.3, owner's decision).** Typing a password on a phone is not
wanted. A request whose real client IP is in `OCD_OPEN_NETS` (nginx forwards it
as `X-Real-IP`, honoured only from `OCD_TRUSTED_PROXIES`) is authenticated
without a cookie: the guarded routes and the `/ws` upgrade accept it and the
client never sees the login form. Outside those CIDRs nothing changes —
password, cookie, rate limit. The accepted risk is that any device on the trusted
networks can read and change drawings, fire test notifications and use the
market-data proxy; the list therefore holds only the LAN and ZeroTier ranges and
is never `0.0.0.0/0`. Plaintext `ws://` broker gateway URLs never use this list: they are checked against
`OCD_GATEWAY_PLAIN_NETS` (loopback always allowed, `wss://` needs neither).

Because there is no SameSite cookie to lean on for those clients, a same-origin
guard replaces it: `PUT`/`POST`/`DELETE` are refused with
`403 {"error":{"code":"cross_origin"}}` when `Origin` names a foreign host or
`Sec-Fetch-Site: cross-site`; requests without `Origin` (curl, smoke, the
notifier) pass, and the `/ws` upgrade is refused the same way.
`POST /api/notify/test` is limited to one call per 10 s (429 otherwise).

The session cookie is `SameSite=Lax`, not `Strict`: the cTrader OAuth redirect
(50.3) is a top-level cross-site GET back to `/api/oauth/ctrader/callback`, and a
`Strict` cookie is not sent on it. Lax still withholds the cookie from
cross-site POSTs, and the same-origin guard above covers the mutating methods.

### Accounts

`GET /api/accounts` lists trading accounts (`label`, `platform`, `mode`,
`hasSecret`, …). A `credential` is stored encrypted and never returned, not
even its id.

A `platform: "ctrader"` account (50.1) stores one JSON object
`{client_id, client_secret, access_token, refresh_token, environment,
login?, account_id?, expires_at?, last_ok?}`; `POST` accepts the object instead
of a string, and `environment` must agree with the account's `mode`
(`demo`/`live`). `GET` adds `connected`, `environment`, `login`, `expires_at`
and `last_ok` for those accounts. `POST /api/accounts/:id/test` runs the
handshake (`docs/CTRADER.md`) over the real venue — app auth, account list by
token, account auth — returns the trader accounts the token can see
(`traderLogin`, `isLive`, `brokerTitleShort`), and stores the chosen pick and
`last_ok`. A token the server says was invalidated is refreshed in protocol
(`2173`), and the new pair is written to the secret **before** it is used; a
restart therefore starts from the refreshed pair. `PATCH {"login": "…"}` sets
the pick without touching the pair. Balance is not read: it needs a trader
request that 50.1 does not make.

#### Keys are per user (69.7)

A stored credential is encrypted with a key derived from the master key file
and the row's `user_id` (`sha256("ocd-secret-user-v1" ‖ master ‖ user_id)`), so
a ciphertext moved to another user's row fails authentication instead of
decrypting — the `WHERE user_id` filter is not the only barrier (design test 5,
`tests/secrets.rs`). `secrets.key_version` says which key a row takes: `0` is
the master key directly (every row written before 69.7), `1` is the user's key.
At startup, after `ensure_owner` assigns the unowned rows to the owner, the
server re-encrypts his rows to the user key once and logs the count; the same
function run the other way (`rekey(owner, false)`) restores the previous deploy
exactly, row for row, and both directions are idempotent, so a half-finished
run resumes at the next start. A row that cannot be decrypted is counted,
left as it is and logged, never fatal. `OCD_SECRET_KEY_MODE=master` runs the
move backwards for every user, which is the supported rollback to a build that
knows only master-key rows (`docs/OPERATIONS.md`). Backups carry both the
database and the key file, so a restore needs no re-key; `tests/secrets.rs`
runs the whole move on a copy of a populated database and checks the row count
before and after.

A source label is unique per user, not globally (`sources_user_kind_label`), so
two accounts may both call their feed "Binance".

### The lab equity record (52.2)

Every fill, close, balance operation and per-minute sample of a paper account
is a row of `lab_equity(account_id, ts, period, kind, balance, equity)`, kept
for the life of the account. `kind` is `fill`, `close`, `deposit`,
`withdrawal`, `reset` or `sample`; the timestamp of a fill or close row is the
broker event's own `ts`, not the wall clock. `paper::deliver` writes the row
after the journal ingest (one per call; `close` wins if a call both filled and
closed), and `paper::spawn` runs a 60 s sampler beside the tick loop, writing
one `sample` row per account that has open positions — a flat account's last
point is its close row. A row has a surrogate id; only a
sample dedupes, through a partial unique index on `(account_id, ts) WHERE kind =
'sample'`, so a restart or a double tick cannot duplicate a point while two
deposits in one second both survive. A row's `period` is the one open at its
own `ts` (the latest `reset` row at or before it), so a close that happened
before a reset stays in the old period.

`POST /api/accounts/:id/balance` `{kind: "deposit"|"withdraw"|"reset",
amount}` moves the balance of a paper account and writes the matching row. A
deposit or withdrawal also moves the funded reference, so a top-up is not read
as profit nor a withdrawal as a loss. A reset requires no open position,
clears positions, working orders and realized deals, sets the balance to
`amount`, and bumps `accounts.period`; the book write, the bump and the `reset`
row share one transaction, and the account's cell lock spans it, so a
concurrent order cannot save the old book over the reset; the old rows keep their period, so the
history is intact and a new period starts at `period + 1`. `GET
/api/accounts` carries `period`.

### Realistic fills (52.3)

`oc_core::broker::CostModel` is the account's `costModel` and the paper broker
holds one. A fill's price is the venue tick moved by the model:

- `spread: "fixed"` with a positive `spreadPips` replaces the feed's spread:
  half the model's spread is put on each side of the **mid**, so a round trip
  costs exactly `spreadPips` whatever the venue charges (an OANDA 0.7-pip feed
  plus a 1.2-pip model is 1.2 pips, not 1.9). A zero `spreadPips`, and
  `spread: "archive"`, keep the tick as it is — the feed's own spread is then
  the cost. A pip is per symbol: `1e-4` for a five-digit FX pair, `0.01` for a
  pair or metal whose tick is `1e-3` or coarser (`PaperBroker::pip_of`).
- `slippagePips` is charged against the order only: a buy pays more, a sell
  receives less, and only on orders that are market executions (market and
  stop). A limit fills at the quote or at its own price, whichever is better,
  and never slips past itself.
- `commissionPerLot` is charged on every deal, entry and exit, as
  `commissionPerLot × lots`; it lands in `Deal.commission` and leaves the
  balance at once.
- `swap` is a switch with nothing behind it: the paper feed carries no
  financing rates, so no swap is charged.

The same widen-and-slip rule is used by protective exits (`check_protective`),
a manual close and `equity()` (at the costed bid/ask, so the spread to close is
already lost). Both stop paths decide the trigger on that same costed quote, so
a working stop and a position stop cannot disagree about the level. A stop exit
fills at the price it gapped to; a take-profit is a limit exit — it pays no
slippage and fills at the costed price that reached it, which is its own level
or better. `Filled` and
`Closed` carry the execution's `commission` (positive, as `Deal.commission`),
and the journal stores it as a negative cost, so `trades.net` matches the
balance a fill leaves behind. Fills are stamped with the `ts` of the tick that reached them
(`PaperBroker::set_time`), so a later tick cannot move money at an earlier time
and a candle's high is never used before it happens. A stop inside a gap fills
at the gapped tick price, not at the stop level, because the fill price is the
market's, not the order's.

The cost model lives in the account row and is applied to the broker when it is
loaded (`PaperDesk::broker`) and when `PATCH /api/accounts/:id` changes it; the
broker's JSON copy is only a snapshot. `costs` carries `#[serde(default)]`, so
a broker stored before 52.3 loads with free fills.

### Cost profiles (56.2)

The feed brokers are data sources; the owner trades on a prop account, so their
spreads are not the trading cost. A **cost profile** is a named set of numbers
per symbol (or per class of symbols) and per **condition**: the typical spread
in pips, `commissionPerLot`, `swap` and `slippagePips`. Classes are derived
from the symbol id (`fx_major`, `fx_cross`, `metal`, `index`, `crypto`, `other`);
a rule targets a terminal symbol (`EURUSD`, `ctrader:EURUSD`) or `class:<name>`.

Conditions and the windows that define them, from kv `oc_costs` (defaults in
the module):

- `red_news` — a `high` calendar event for a currency in the symbol, from 5
  minutes before to 15 minutes after (`redNewsBefore`/`redNewsAfter`);
- `news` — any other impact, same window (`newsBefore`/`newsAfter`);
- `rollover` — the nightly window, `20:55`–`21:05` UTC by default;
- `session_open` — the first 15 minutes of a configured session (default
  sessions, `oc_sessions`);
- `normal` — everything else.

Precedence is `red_news` > `news` > `rollover` > `session_open` > `normal`:
a high-impact release outranks an ordinary item whose window also holds. An
unreadable `oc_costs` logs and uses the defaults rather than stopping a report.

Three sources, in this order:

1. **recorded** — the spread the venue itself showed, from `spread_m1`
   (one row per symbol per minute: `min`, `avg`, `max` in pips). The sampler
   reads each streamed quote every 5 seconds and flushes the minute, so the
   columns are samples, not a time-weighted mean. A quote that stopped arriving
   (older than two sample intervals) is skipped: a dead feed never becomes the
   cost of record. `ctrader` sources are the
   owner's own account feed and record as themselves; every other venue is a
   pure feed broker and is marked `proxy: 1` — a labelled stand-in, never a
   silent substitute. A recorded minute older than 5 minutes is not used: it is
   not what an order is about to pay.
2. **profile** — the account's profile (`costProfile`), a symbol rule before a
   class rule.
3. **default** — the built-in per-class numbers (`Default (built-in)`,
   `GET /api/costs/profiles` first row). They are `normal` plus a multiplier
   for the widening conditions, labelled as not measured.

A condition with no rule anywhere falls back to the symbol's `normal` rule and
the answer says `fellBackTo: "normal"`. `GET /api/costs/spread?symbol=&profile=&at=`
returns that decision: `condition`, `spreadPips`, `spreadSource`, `proxy`,
`recordedAt`, `class`, `fellBackTo`, commission, swap and slippage.

Statistics per condition never average mixed conditions, and never mix venues:
`GET /api/costs/stats?symbol=&from=&to=` returns, for each condition with rows,
the sample count, **median**, **90th percentile** (nearest rank), min and max of
the per-minute `avg`. The owner's own recorded spreads and a pure feed broker's
proxy rows never share a bucket: when a condition has only proxy rows the bucket
reports them and `proxySamples == samples`, and when owner rows exist they set
the bucket with the proxy rows excluded rather than averaged in. `GET /api/costs/coverage?symbol=&profile=&from=&to=`
(31 days at most) returns `recorded`, `proxy`, `profile`, `profileFallback`
(minutes where the profile had no row for the condition and used `normal`) and
`default` minutes, plus the fractions of the whole period — a report of 56.9
quotes that line per symbol.

The profile endpoints are session-only and audited (`cost.profile_create`,
`cost.profile_update`, `cost.profile_delete`); a profile an account still
trades on cannot be deleted (`409`), because that would silently turn its costs
into defaults. A rule with an unknown condition, a negative number, a duplicate
target-and-condition or a target that is neither a symbol nor a known class is a
`400`; a whole write commits or none of it does. A rule's spread of `0` means
"keep the feed's own quote" — the paper broker then charges no explicit spread.

An account picks a profile with `costProfile` on `POST /api/accounts` (paper
accounts only: a live account's costs are its broker's) and
`PATCH /api/accounts/{id}`; `""` means the account's own `costModel` of 52.3.
Setting `costProfile` or `costModel` by `PATCH` is session-only, like a route
change: an agent's bearer token may not lower the costs its own results are
measured with, and both appear in the `account.update` audit detail.

On each market order the profile's numbers are resolved for that symbol and
time and set on the broker, so the fill pays them; a profile that cannot be
resolved refuses the order rather than falling back to a free default, and the
order result carries the `cost` it used (`spreadSource`, `proxy`,
`fellBackTo`). The broker holds one cost set, so a later order on another
symbol also changes what a resting order or an open position pays; the shared
execution model of 56.6 gives each order and position its own snapshot, which
is where this moves.

`spread_m1` grows by 1 440 rows per symbol per day. Measured on this box's
SQLite: **99 B/row** for 200 000 rows, so one symbol-year is about 52 MB and ten
watched symbols about 0.5 GB/year. It is not pruned by this step; an archive
budget (56.7) decides when it should be.

### The paper lab (52.1)

A `platform: "paper"` account is a lab account. The starting balance, currency
and accounting mode stay in the `paper_broker` row that 44.2 wrote; the account
row adds only what a paper account never had: `description`, `goal`,
`hypothesis`, `leverage` (0 = the venue's), `costModel`, `limits`, `kind`
(`human`, `agent`, `strategy`), `status` (`active`, `paused`, `finished`),
`statusReason` and `finishedAt`. Every column has a default, so an account
created before the model reads as an active human idea with no costs and no
limits.

`costModel` is `{spread: "fixed"|"archive", spreadPips, commissionPerLot,
swap, slippagePips}`; 52.3's fills read it (see below). `limits` is
`{maxDailyLoss, maxTotalDrawdown, maxOpenPositions, maxLots, allowedSymbols,
tradingHours: {from, to}}`, every field optional; a missing limit is not
enforced. Limits are checked in front of the broker on
`POST /api/trading/orders`, so every client sees one refusal: a breach answers
`400 {"error":{"code":"limit_breach","message":"maxLots limit breached: …"}}`
and names the limit. A total-drawdown breach instead answers
`409 account_paused`, sets the row to `paused`, and writes the reason to
`lab_journal` (`kind: "pause"`); later orders are refused with
`account_paused` without reaching the broker. Drawdown is measured from the
starting balance against live equity (balance plus open positions at the last
quote), not from a running peak; 52.2's equity record is where a peak becomes
available. Realized PnL is credited to `balance` by every closing deal, so a
closed loss still counts against the limits. Closing and risk-reducing orders
are not checked; a `PATCH` that raises a working order's lots is checked like a
new order, and the status is read before the broker sees the tick. A pause
cancels the account's working orders, because `paper::tick` fills a resting
order without reading the account row. An unknown key inside `limits` or
`costModel` is a hard `422`: a misspelt `maxDailyLos` would otherwise be a
limit that silently does not exist.

Instead of pasting a pair, `GET /api/oauth/ctrader/start?account=<id>` returns
`{url, redirectUri, scope}` for the account's stored client id: the
authorisation URL with scope `accounts` and a random `state` kept server-side
for ten minutes. `GET /api/oauth/ctrader/callback` consumes that state once,
exchanges the code at `https://openapi.ctrader.com/apps/token` (a GET whose
parameters are in the query string; it answers 200 for an error, so the body's
`errorCode` is what counts) and stores the pair in the account's secret with
`expires_at`. The state is bound to one account, so a code cannot land in
another one. The callback needs the session (`SameSite=Lax` is what lets the
browser carry it on cTrader's top-level redirect); a wrong, expired or reused
state is a 400. The redirect URI is `<origin>/api/oauth/ctrader/callback`, with
`OCD_PUBLIC_URL` as the origin when set and the request's `Host` +
`X-Forwarded-Proto` otherwise; the form shows the exact value to register at
openapi.ctrader.com. The form is Settings → Trading settings →
Accounts → Add: a `ctrader` account shows Client ID, Secret, Access token and
Refresh token (password inputs, empty every time), a Demo/Live switch, a Test
button that lists the token's trader accounts to pick from, and Save. The card
afterwards shows connected / token expired, environment, login, expiry and a
Reconnect button that opens the same form for a new pair. Cancel after a Test
deletes the draft the test created — testing never leaves a stray account.

### The lab dashboard (52.4)

`GET /api/lab/accounts` is the screen's list: every `platform: "paper"` row with
`balance`, `equity`, `openPositions` and `drawdown` (`initial - equity`, so it
is negative while the account is up), read from the broker the server already
runs — no second bookkeeping. `GET /api/lab/accounts/:id` is one account's
page: the same row plus `initialBalance`, the open `positions` as the broker
serialises them, and `curve`, the `lab_equity` rows of 52.2 oldest first
(capped at 5 000). A non-paper account answers `400 bad_request`; neither
endpoint writes, so a lab page cannot place an order. The UI is the bottom
panel's Lab tab (`src/pages/trading/LabPanel.tsx`, lazy-loaded like the
journal): it reloads when `/ws` reports a trade for an account it lists, and
its compare chart normalizes each curve to that account's first sample, so
accounts funded differently are comparable. The cost line spells out that a
result is not swap-inclusive ("swap: not charged", 52.7).

### Finish, archive and clone (52.5)

`POST /api/accounts/{id}/finish` takes `{note}` and makes the account an
archive: `status: "finished"`, `statusReason` = the note, `finishedAt`. A
finished account refuses every write — an order is `409 account_finished`
(`lab::status` runs on every order path), a deposit/withdraw/reset and a
`PATCH` are the same refusal, and `DELETE` is refused too: the closing note and
the `lab_equity` rows cascade with the row, so the report would be destroyed
with it. Finishing needs a flat account (`409 open_positions`), and it runs the
flat check, the cancel of every working order and the status write under the
broker lock; `place` and `modify` read the account row after taking that same
lock, so an order accepted just before a finish cannot land after it. The
report itself is unchanged by time: `/api/journal/stats?accounts=<id>` and the
`lab_equity` curve only ever hold that account's rows.

`POST /api/accounts/{id}/clone` takes `{goal}` and creates a new account from
the source's settings (platform, mode, group, tags, policy note, description,
hypothesis, leverage, `costModel`, `limits`, `kind`, `trading_enabled`), funded
with the source's `initialBalance` and its currency/accounting mode. History is
not copied: the clone starts at `period` 0 with no trades, no positions and no
equity rows. `goal: true` carries the goal text over; the default is a new
experiment with only the hypothesis. A finished or paused source clones — that
is how a round is restarted — and the clone is always `active`. The audit
records `account.clone` with the source id (the `account.create` row names only
the new account).

Export is 42.x's own work: `POST /api/journal/export` with
`{"format":"obsidian"|"csv","filters":{"accounts":"<id>"}}` is the finished
account's markdown (with its journal screenshots as assets) or its CSV. The Lab
tab surfaces both, plus Finish and Clone.

### Agents and the lab (52.6)

An MCP token is an agent, and a lab account knows which token created it:
`accounts.lab_owner` holds the token id (NULL for an account made in the
terminal). `/mcp` carries seven lab tools — `lab_create`, `lab_list`,
`lab_get`, `lab_stats`, `lab_equity`, `lab_finish`, `lab_clone` — and every one
of them answers the same `not_found` for an account owned by another token or
by nobody, so existence is not leaked. `lab_create` and `lab_finish`/`lab_clone`
need the `trade` scope; the four reads need `journal`. They are thin wrappers
over the HTTP handlers of 52.4/52.5, so the rules (flat account to finish, no
order after finish, clone copies settings only) are the same code.

A token carries `max_lab_accounts` (default 5) and the quota counts the
accounts it owns that are not `finished`: a create or a clone past the cap is
`409 lab_quota`, and finishing one frees a slot. The pre-check runs before the
insert and a second count runs after it (`settle_quota`), because two
concurrent creates can both pass the first; the loser is deleted before it is
returned, so a race costs a retry and never an extra account. The owner is a
column of the create itself (`CreateBody::lab_owner`, not an HTTP field), so a
row is never briefly ownerless and never escapes the count. `lab_list` selects
the owned ids first and builds rows only for them: another tenant's broken
account cannot fail this list. Every MCP call is audited as `mcp.call` with
`actor: "agent:<id>"` (51.5), so a lab write shows the agent, the tool and its
arguments; the account's own row does not repeat it.

The gap this section once recorded — `journal_stats` and `journal_search`
answering for any account — is closed by 51.5: `journal_api::where_of` takes
`TradeQuery::visible_accounts` and every journal reader goes through it, so a
restricted agent sees only its own accounts (and, always, its own labs).

Two pieces of this step wait for their own step: the
`ocd://lab/{id}/report` resource is 51.2's primitive, and an agent trading a
lab account on its own is the `auto` mode of 51.6. Until then an agent reads and
manages accounts; the owner (or the terminal) places the orders.

### Backups (53.1)

`ocd backup create [--with-archive]` writes one snapshot to
`OCD_DATA_DIR/backups/<utc timestamp>/` (on the box `/data/backups/…`) and keeps
the newest three. `POST /api/admin/backup?withArchive=true` does the same from
the running server; the snapshot holds every user's rows and the attachments
index, so the route is `Access::OwnerOnly` (69.11): no token reaches it, and a
second user's session is refused by name (`owner_only`), while the owner's
session still can.
Neither needs the trader password: the command reads `OCD_DB` and
`OCD_DATA_DIR` only, so a box whose password changed can still back itself up.

The database copy is `VACUUM INTO`, not a file copy: SQLite holds a read
transaction for the copy's duration, so the snapshot carries every row
committed before it started, has no `-wal` beside it, and the live writer keeps
running. `PRAGMA integrity_check` runs on the copy and a failure removes it.
`archive_candles` is deleted (and `VACUUM`ed) from the copy unless
`--with-archive`: the archive can be fetched again and would otherwise be most
of the file. `master.key` is never part of a snapshot — a backup that carried
the key would carry the secrets it protects; 53.2 fetches the key separately
and stores it encrypted.

`manifest.json` carries `createdAt` (the directory's own name, so two snapshots
in one second stay distinct as `<stamp>` and `<stamp>-2`), `schema_version`
(the newest applied migration, read from the copy), `ocd_version`,
`withArchive`, `bytes`, `files` (`name`, `bytes`, `sha256` of each database) and
`attachments` — every row of the attachment store with the sha256 of the file,
so the pull can copy only what it does not have. A missing database is a clear
error before anything is created; any later failure removes the directory, so a
timestamp in `/data/backups` is always a complete snapshot. The directory is
claimed with `create_dir`, so two concurrent snapshots cannot merge.

### Pulling a backup (53.2)

`ocd-cli backup pull` runs on the laptop. The box is never reachable from the
laptop on demand, so the laptop pulls: one `ssh <target> <command>` per step,
through the user's own `~/.ssh/config` and keys. There is no credential in the
tool and no agent on the box.

```bash
ocd-cli backup pull --from <box-user>@$OCD_HOST \
  --remote /data --local ~/.local/share/ocd-backups
```

Defaults come from `OCD_CLI_BOX`, `OCD_CLI_REMOTE_DIR` (`/data`),
`OCD_CLI_BACKUP_DIR` (`~/.local/share/ocd-backups`), `OCD_CLI_REMOTE_CMD`
(`ocd`, so `docker exec opencharts-api ocd` works), and `OCD_CLI_KEY_FILE`
(`<local>/master.key.enc`).

The pull asks the box for `ocd backup create --json`, reads the manifest, then
copies each database into `<local>/<createdAt>/` — to `*.partial` first, and
onto the final name only after the sha256 matches; a mismatch removes the
partial and fails. Files already present with the right hash are skipped, so an
interrupted transfer resumes. Attachments go into `<local>/attachments/<sha256>`
(a content-addressed store): a file the laptop already has is never transferred
again, whatever snapshot names it. `manifest.json` is written last, so a
directory that has one is a complete snapshot.

`master.key` is fetched once, and only when no local sealed key exists: 32 bytes
sealed with argon2id (the passphrase) and XChaCha20-Poly1305 into
`master.key.enc`. The passphrase is asked on the terminal (`stty -echo`) or read
from `OCD_CLI_PASSPHRASE`; it is never an argument, never sent to the box and
never written beside the key. A pull that cannot reach the box exits non-zero
with one line and creates nothing.

Retention on the laptop: the union of the latest 14 distinct days and the
latest 8 distinct ISO weeks, each keeping its newest snapshot; the new snapshot
is always kept. Only directories with a `manifest.json` are candidates.

`GET /api/admin/backup/status` (also owner-only) names the newest completed
snapshot — a directory under `OCD_DATA_DIR/backups` with a `manifest.json` — and
its age: `{"last": {"name", "createdAt", "bytes"}, "ageSeconds",
"staleAfterSeconds": 259200, "stale"}`. A half snapshot is skipped, so the line
never names one. Settings → Data shows it and turns red past three days.

### Restoring a backup (53.3)

```bash
ocd-cli backup restore 2026-12-11T08-00-00Z --to /srv/ocd-restored
ocd-cli backup verify 2026-12-11T08-00-00Z
```

`restore` builds a complete data directory: every database in the snapshot
(hash-checked before it is written, copied to `*.partial` and renamed), every
attachment pulled into `<local>/attachments/<sha256>` written back to its path
under `--to`, and the sealed `master.key.enc` opened with the passphrase and
written as `<to>/master.key` at mode 0600. It then opens each database
read-only, runs `PRAGMA integrity_check` and prints the counts (trades, journal
notes, attachments, sources) next to the ones `verify` prints for the same
snapshot, which is the comparison with the box.

The destination must be empty. `--force` allows a non-empty one, and the CLI
still asks for the word `restore` (or `--confirm restore` when stdin is not a
terminal) so a `--force` in a timer cannot silently overwrite a live data
directory. A forced restore removes stale `ocd.sqlite-wal`/`-shm` beside the
database it replaces: SQLite would otherwise replay them into the fresh copy.

`verify` is the read-only half: manifest names are validated, every database
hash is re-checked, each attachment in the store is re-hashed when the store is
present, and every database is opened for `integrity_check` and counts. Run it
after a pull and before a restore.

The whole path — box snapshot, pull through a local fake `ssh`, verify, restore
into an empty directory, then `db::open` plus `SecretStore::from_file` on the
restored tree and the stored secret decrypted — is
`crates/ocd/tests/backup_roundtrip.rs`. It runs in the server job under its own
`Backup restore drill` step (54.6), so a broken restore is a named red check
rather than a line in the `cargo test` log.

### Liveness and outages (53.5)

Two tasks in `src/liveness.rs`, both started by `main`; neither touches a
request path.

- **Heartbeat.** Once a minute, `GET` the URL in `oc_watch.heartbeatUrl` (for
  example a healthchecks.io ping URL; empty is off). A failing beat is one
  `warn!` line and nothing else: the loop never retries early, so a dead
  endpoint cannot slow the server. A URL that is not `http(s)` is refused with
  a log line.
- **Source outage.** Every five seconds, each enabled source's newest tick
  (`AppState::last_tick(row.id)`, written in memory by the pricing feed under
  the registry row id, or the venue when the feed came from the environment) is
  compared with `oc_watch.sourceTimeoutSeconds` (default 120, non-positive means
  the default). Keying by row, not by the tick's symbol, is what lets two
  cTrader accounts and bare OANDA ids (`EURUSD`) be told apart. Silence past the window sends one message through every configured
  channel (`binance: no tick for 3 min`) and the first tick afterwards sends one
  recovery (`binance: ticks are back`). The set of namespaces already reported
  is the state, so a silent source does not flood the chat once per poll; a
  recovery needs two consecutive polls with a tick, so a feed flapping around
  the window does not send a message pair per cycle. A row that is disabled or
  deleted while down leaves no state and no recovery. A heartbeat URL is the
  credential of a ping service, so its path is never logged: only the host and
  the failure class.

`oc_watch` is an ordinary kv row (`GET`/`PUT /api/kv/oc_watch`), so Settings →
Notifications owns it and a change applies on the next poll. Writing it needs
the `admin` scope (`api_tokens::required_scope`), unlike other kv keys: a
journal token minted for a phone must not be able to repoint the heartbeat. `GET /api/sources`
carries `lastTick` per row (server seconds, `null` when none since start), which
is what the Sources page's "tick 4 s ago / no tick yet" line reads.

The restored directory is what the box's `OCD_DATA_DIR`/`OCD_DB` and
`OCD_MASTER_KEY_FILE` point at: `ocd.sqlite` plus `master.key`, so the server
starts on it and decrypts every stored credential. The key file fetched at pull
time is never plaintext on disk; restore is where it becomes the plaintext key
the server reads, and only inside the restored directory the operator chose.

### Push

- `GET /api/push/key` → `{ "publicKey": "…" }`, or `null` when the server has
  no VAPID keys; the browser passes it to `pushManager.subscribe`.
- `POST /api/push/subscribe` with the browser `PushSubscription`
  (`{endpoint, keys:{p256dh, auth}}`) → `{ "ok": true }`. Endpoints are
  upserted; a `404`/`410` from the push service deletes the row.

### Key-value (sync)

The terminal already funnels drawings, templates and journal through
`StorageDriver` (string key → string value). The server stores exactly that,
with a revision for conflict detection.

- `GET /api/kv?prefix=oc_` → `[{key, rev, updatedAt}]`
- `GET /api/kv/:key` → `{key, value, rev, updatedAt}` or 404
- `PUT /api/kv/:key {value, baseRev?}` → `{rev}`; `baseRev` mismatch → 409
  with the current `{value, rev}`
- `DELETE /api/kv/:key {baseRev?}` → 204; `baseRev` mismatch → 409 with the
  current record. A delete leaves a tombstone, so the key keeps its `rev` and a
  later recreate continues from it (`rev` never goes backwards).

Values are opaque strings to the server **except** the drawing keys
(`oc_drawings_<SYMBOL>`), which the alert engine parses. A drawing value the
engine cannot parse is stored anyway and logged; sync never fails because of
alert parsing.

Conflict policy: last write wins per key, but the client sends `baseRev` and on
409 reloads and re-applies its change for list-shaped values (drawings: merge
by drawing `id`). No CRDTs.

### Keys kept outside `StorageDriver`

Drawings (`oc_drawings_<SYMBOL>`), templates and journal entries already went
through the adapter. Everything else the terminal saved to `localStorage` now
goes through `src/lib/user-data.ts`, which writes the device cache and forwards
to the adapter's `StorageDriver` when one is installed:

- `oc_indicators`, `oc_volume_removed` — placed indicators and volume state
- `oc_favorite_timeframes`, `oc_custom_intervals` — toolbar intervals
- `oc_chart_templates` — saved chart templates
- `oc_indicator_source_revisions` — editor undo history per plugin type
- `oc_replay_interval` — replay step size
- `trader_prefs:<user>` (legacy `trader_prefs`) — chart preferences
- `watchlist_favorites` — starred instruments

Device-local only, never synced: `tf_<SYMBOL>`, `oneClickTrading`, `theme`,
`active_account`, session tokens, and panel/visibility flags. They describe
this browser, not the account.

### Market data

- `GET /api/symbols` → the same `Symbol[]` the OANDA adapter returns today,
  unioned over every configured venue and carrying `source` (`oanda`,
  `binance`, `bybit`) and `market` (`fx`, `spot`, `perp`). A listing the venue
  reports as not trading is not in the list, and neither are Binance dated
  contracts, TradiFi perps (equities, metals) or Bybit `LinearFutures`/USDC
  contracts: the list is what this terminal can chart. The reply comes from
  the lists the server refreshes every 10 minutes and never from a request
  that fetches them; a venue whose first list has not landed is absent and
  named in `X-Ocd-Pending: binance:spot,…`, and a failed refresh keeps the
  last good list. Each row also carries the venue's own lot grid and stop
  distance — `lotStep`, `minLot`, `maxLot`, `minStop` (57.3). cTrader fills
  them from `2117` (`stepVolume`/`minVolume`/`maxVolume` over `lotSize`, and
  `slDistance`/`tpDistance` in points, the wider of the two); a venue that says
  nothing, or a percentage distance that needs the price, leaves the field 0
  and the terminal's default (`0.01`/`0.01`/`100`) stands in. The paper
  routes and the manager size with those numbers, so a lot the venue would
  refuse is refused before the wire.
- A symbol name has two spellings and one rule between them (57.8): the venue
  writes `EUR_USD`/`NAS100_USD`, the terminal's id drops the underscore
  (`EURUSD`/`NAS100USD`), and every other venue's id is its own name. A
  configured name is resolved to the terminal id where it enters — the archive
  set, a manual backfill, the archive's read routes — by
  `VenueSymbol::canonical`, so the archive keys rows by the id and answers a
  query made with either spelling. A name the venue does not list is one
  warning and a recorded check: it is not retried every worker tick, and the
  archive of the other symbols continues. `/api/archive/status` keeps it, with
  zero rows, as the status line.
- The M1 cache stores only closed OANDA bars and answers only when it covers
  the whole requested window; otherwise the request goes upstream. A stream
  reconnect backfills the missed minutes from OANDA.
- `GET /api/candles?symbol&timeframe&limit&fromMs&toMs` → `Candle[]`, same
  paging semantics as `oanda-adapter.ts` (never send OANDA both bounds).
  `timeframe` takes the chart id (`15m`) or the OANDA name (`M15`), and each
  venue answers for its own intervals (Binance has `3m`/`2h`/`8h`, Bybit has
  `6h`/`12h`, OANDA has `3h`); anything that venue lacks is `400
  {"error":{"code":"unknown_timeframe",…}}` naming it and its ids. A reply
  anchored on `toMs` returns the newest bars, as the chart expects.
- The cTrader source (31.3) serves `ctrader:EURUSD` ids: the symbol list comes
  from `2115` joined with the `2117` entities, the tick size is `1e-<digits>`
  parsed as a decimal, and the category is metals/forex/index by name. It has
  no seconds and no `2h`/`3h`/`8h` bars; `1m`–`30m`, `1h`, `4h`, `12h`, `1d`,
  `1w`, `1M` are the ones `ProtoOATrendbarPeriod` offers. Prices are integers
  in 1/100000 of a unit and the bars are relative to their low: `open =
  low + deltaOpen`, rounded to `digits`. History pages backwards from `to` with
  a `count` (the OANDA rule, 25.4), and a bar that exists only where ticks
  arrived — an empty minute is a gap, not a flat bar.
- The cTrader live feed (31.4) subscribes the five defaults
  (`EURUSD,GBPUSD,USDJPY,XAUUSD,US500` as `ctrader:` ids) plus every symbol a
  tab or an alert watches, merges each `2131` delta with the symbol's last
  quote and publishes it on the tick bus as `ctrader:EURUSD`, so the `/ws`
  fan-out and the alert engine need no venue knowledge. A dead refresh token is
  not retried: the supervisor writes `ctrader token expired, re-authorize` on
  the row and stops; the owner re-authorizes in the settings screen, which
  stores a new secret and restarts the feed on the next poll.

### Data sources (50.4)

`GET /api/sources` lists one row per venue or account: `{id, kind, label,
environment, enabled, status, hasSecret, updatedAt, symbols}`. `POST /api/sources`
takes `{kind, label, environment, enabled, fields, symbols}` and stores `fields`
as one JSON object in the encrypted store (39.1); `PATCH` replaces the fields
wholesale, `DELETE` removes the row and its secret. No response, log line or
audit row ever carries a field value.

`symbols` is the row's own stream set (50.9): terminal ids such as
`ctrader:EURUSD` or `binance:BTCUSDT.P`. An empty list means the kind's
defaults — the venue's five for cTrader, `OCD_SYMBOLS` for OANDA,
`OCD_CRYPTO_SYMBOLS` for the crypto rows. A name is checked against the list
the venue has already sent; a typo is refused with the nearest names
(`ctrader:EURUSDD is not listed by ctrader; nearest: ctrader:EURUSD, …`), and an
id from another venue is refused with the right prefix. A symbols-only edit
does not rebuild the feed: the running cTrader socket gets `2127`/`2129`
deltas (subscribe the added, unsubscribe the removed), so a tab's interest and
a settings edit cost no handshake. Changing a field, label or secret still
rebuilds that row's feed on the next poll.

`GET /api/sources/kinds` is the same declaration the server validates against:
per kind, its label, help text, environment list and fields (`key, label,
secret, required, help, link`). The settings form renders that list, so a new
kind is a table entry, not a new screen. Kinds: `oanda` (token, account),
`binance` and `bybit` (public, no fields) and `ctrader` (client id, secret,
tokens, login). Kind labels name the protocol, not a broker (50.8): `ctrader`
is "cTrader", and the row's label is the user's own text ("Pepperstone demo",
"FTMO live"). The label is also the symbol prefix when a kind has more than one
row: the first is `ctrader:`, the others `ctrader.<label>:` with the label
lowercased and cut to `[a-z0-9-]`.

The screen is Settings → Sources (`src/pages/trading/DataSourcesPanel.tsx`). It
renders the declarations and knows no vendor, so a new kind needs no UI code.
A public venue is one click; a keyed one opens the declared fields, and a
secret field is a password input that starts empty every time — "replace"
rather than "edit", because the server never sends a value back.

Each row carries an `owner`, filled with the single current user (`OCD_OWNER`,
default `owner`) and filtered by on every read, write and status update (50.7).
Today that is one value for every request; adding real users later needs no
data migration.

The feed set follows the rows: `main` re-reads the enabled rows every 5 s and
rebuilds the supervisors, the instrument refresh and the REST sources when the
set, a label, an environment or a secret changed — deleting or disabling a row
stops its feed within one poll, no server restart. With **no rows at all** the
environment decides, which is what a first start before the import, or a
deployment without `OCD_MASTER_KEY_FILE`, runs on.

`POST /api/sources/:id/test` answers `{ok, detail?, error?}`. A public venue
says there is no key to test; `oanda` fetches the instrument list; `ctrader`
runs the handshake of 31.2 (app auth, account list, account auth) and reports
the accounts it can see. An expired access token is refreshed in protocol and
the fresh pair is written into the row's secret **before** it is used, so a
restart keeps it without the owner editing anything. A refused refresh token is
not retried: the row's status becomes `ctrader token expired, re-authorize` and
the feed waits for an edit.

The row's `status` is what the feed found out: `new` (never started), `ok`
(the instrument list landed), `unreachable` (transient, retried with the
usual 1 s → 60 s backoff) and `auth failed`. A refused credential is not
retried at all — waiting cannot fix a key, so the feed for that row stops and
only a changed row (a new token, an edit) starts it again. A stale status
never blocks a request: `/api/candles` and `/api/symbols` read the client the
last poll installed.

### WebSocket `/ws`

One socket per tab, JSON messages, server → client:

- `{"t":"tick","symbol","bid","ask","ts"}`
- `{"t":"kv","key","rev"}` — another device changed a key
- `{"t":"settings.changed","ns","rev"}` — another device wrote a settings
  document (69.8). Only the owner of that document hears it; the device fetches
  `/api/settings/:ns` itself, so a large document is not fanned out, and a
  device that was closed catches up in the startup `bootstrap`.
- `{"t":"alert","id","symbol","kind","price","ts","message"}`
- `{"t":"state","oanda":"connected|reconnecting|down","sources":{"binance:spot":"connected",…}}`
  — `oanda` is kept for the client that only knows one venue; `sources` covers
  every stream, one entry per `venue:market`.

Client → server: `{"t":"interest","symbols":[...]}` (at most 100 symbols per
socket; a bigger set is refused whole with `{"t":"error",
"code":"interest_too_large"}` and the socket keeps its previous set) (maps
`setSymbolInterest`). Heartbeat ping every 20 s; the client reconnects with
backoff and re-sends interest. A socket silent for 60 s, or one that falls
behind the server's event buffer, is closed: the client reconnects and resyncs
rather than silently missing a change. The instrument list fetched at startup maps
terminal symbols to the venue's spelling (`DE30EUR` → `DE30_EUR`,
`bybit:BTCUSDT.P` → `BTCUSDT`); a symbol missing from the lists — unknown, or
halted at the venue — is dropped with a warning instead of breaking the stream
for every tab. Ticks and alerts carry the terminal id (`bybit:BTCUSDT.P`), so
a native `BTCUSDT` never has to be guessed between venues.

### Alerts

- `GET /api/alerts/events?limit=&drawingId=` → fired alerts, newest first;
  `drawingId` is the per-alert history (each row carries `drawingId` and `condition`)
- `POST /api/alerts/preview` → `{ symbol, days, drawing }` evaluates the drawing
  against archived M1 closes in the last N days and returns the events/count;
  the reply names `basis: "m1_close"` (close-to-close, not intrabar wicks) and
  never writes alert events
- `POST /api/notify/test` → sends a test message through every channel

### MCP and the capability registry (51.1)

`server/crates/ocd/src/capabilities.rs` is the one table: a row per capability
with `name`, `title`, `summary`, `scope` (`read`/`journal`/`trade`/`admin`),
`effect` (`read-only`/`writes-data`/`moves-money`), `idempotent`, `destructive`,
`max_output_bytes`, and the input/output schema builders. Dispatch is still
`mcp::execute`; the table holds metadata only.

- `tools/list` is generated from it, filtered by the token's scopes, and each
  tool carries MCP `annotations` derived from the row: `readOnlyHint` from
  `effect`, `destructiveHint`, `idempotentHint`, `openWorldHint: false`.
- `GET /api/openapi.json` carries `x-ocd-tools`, the same table with title,
  summary, scope, effect, `idempotent`, `destructive`, the byte cap and both
  schemas. A test compares its names (and its effect/idempotent/destructive
  flags) with the registry, so the document cannot drift from `/mcp`.
- `tools/list` does not advertise `outputSchema`: these tools answer with
  content blocks, and MCP would require `structuredContent` for an advertised
  schema. The output schema still lives in the row and in `x-ocd-tools`.
- The result cap is the row's `max_output_bytes` (the executor passes it to
  `capped`), so a capability that returns binary content can declare a larger
  bound than the 32 KB text default without a second constant in the dispatch.
- There is still no money-moving tool; the rows that will be `moves-money`
  arrive with 51.6, and 51.9 adds `side: browser` rows for the terminal's own
  commands, so both surfaces read one declaration.
- The journal tools need `journal` even to read (stricter than the HTTP
  middleware), and the list is ordered as the table is written so a client's
  cache does not churn.

### MCP resources and subscriptions (51.2)

`server/crates/ocd/src/mcp_resources.rs` makes read-only objects addressable
over `/mcp`:

| URI | Scope | What |
| --- | --- | --- |
| `ocd://journal/trade/{id}` | `journal` | one trade with fills, notes and attachments |
| `ocd://journal/trade/{id}/screenshots` | `journal` | that trade's attachment rows |
| `ocd://account/{id}` | `read` | one configured account |
| `ocd://account/{id}/equity` | `journal` | the `lab_equity` record of a paper/lab account (the `lab_equity` tool's scope) |
| `ocd://lab/{id}/report` | `journal` | one lab account's page; another token's account is `not_found` (52.6) |
| `ocd://symbols/{symbol}` | `read` | contract size, tick size and costs |
| `ocd://calendar/today` | `read` | today's economic events (UTC day) |
| `ocd://sessions` | `read` | the configured sessions |
| `ocd://alerts` | `read` | price lines with an alert enabled |
| `ocd://strategy/rules` | `read` | the owner's rules, markdown, edited in Settings → Strategy |

- `resources/list` returns the four fixed resources plus the recent 50 trades,
  the configured (non-lab) accounts and this token's own lab accounts;
  `resources/templates/list` returns the templates. Both are filtered by the
  token's scopes, so a `read` token never sees a trade URI, and a token never
  sees another token's lab account, in the list or through
  `account/{id}`/`account/{id}/equity` (the 52.6 ownership rule).
- A read calls the handler the HTTP route already uses (`journal_api::get_trade`,
  `accounts::get_one`, `lab_api::get`, `market::symbols`, …), so ownership,
  not-found and shape are the same code. The result is capped at
  `mcp::CAP_BYTES`: JSON is passed through `capped` and says `truncated`, a
  markdown body is cut at a char boundary with `[truncated: n of m bytes]`.
- `resources/subscribe` validates the URI and scope and remembers the pair per
  token. `GET /mcp` is an SSE stream carrying
  `notifications/resources/updated` and `notifications/resources/list_changed`;
  it is the only server-to-client channel (the POST replies stay one-shot).
- A change is published by the writer, after the write commits: `kv::put` and
  `kv::delete` for the strategy row and the alert drawings, the journal trade
  and attachment writes, the account writes, the `lab_equity` insert, and
  `mcp::write_drawings`. One write, one event, for every writer (UI, CLI or
  agent) — not once per route.

### Agents, quotas and audit (51.5)

Every API token is an agent. `api_tokens` carries `kind` (assistant, strategy
or script), `allowed_accounts` (empty means every configured account),
`rate_limit_per_minute`, `daily_quota`, and the day/usage counters.

- `server/crates/ocd/src/agents.rs` is the enforcement point. Every method but
  `ping` goes through `admit`: a conditional `UPDATE … WHERE minute_start !=
  minute OR calls_minute < rate_limit_per_minute` takes the per-minute slot,
  then a second one takes a daily slot (`calls_day != today OR calls_today <
  daily_quota`). Both are counters on the token row, not counts of finished
  audit rows, so a burst of parallel calls cannot all see "one slot left", and
  the row resets itself on a new minute and a new UTC day. A call refused for
  either reason is audited with `result: "refused"`, the reason and the agent
  id; refusal rows are capped at 5 per agent per minute, so a hammering agent
  cannot grow the audit table. Inside `tools/call` the refusal keeps the
  tool-result shape (`isError`); any other method gets a JSON-RPC error
  (`-32000`, `data.code` = `quota_exhausted` / `rate_limited`).
- The audit actor of a bearer token is `agent:<id>` — on MCP *and* on `/api`
  once `require` has resolved the row; a password session stays `owner` and an
  open network `network:<ip>`. `last_used_at` is the agent's last-seen stamp.
  `GET /api/api-tokens` adds the kind, limits, today's usage and the five most
  recent calls per agent, which is what Settings → Agents lists beside the
  Revoke button (two-step; the plaintext is gone after creation). Revocation
  deletes the row, so the very next request is `401`.
- `allowed_accounts` is enforced where the data is: `journal_api::where_of`
  ANDs the agent's visible set for `journal_search` and `journal_stats` (via
  the skipped `TradeQuery::visible_accounts`/`include_unassigned`, which a
  client cannot set), single trades and attachments are checked by account,
  resource reads *and subscriptions* are checked before the URI is served, and
  `resources/list` filters both the account list and the recent-trade list.
  The visible set is `allowed_accounts ∩ configured accounts` (an empty list
  means every configured account) plus the token's own labs; another token's
  lab is never visible, and `allowedAccounts` refuses a lab id at creation. An
  accountless trade is the owner's, so only an unrestricted agent sees one; an
  empty intersection is `0 = 1`, never "everything".
- `/api` has no per-account filtering, so a token with a non-empty
  `allowed_accounts` is refused there (`403 restricted_agent`) and must use
  MCP, the one surface with the check. `GET /api/audit` is owner-session only:
  the rows carry every agent's arguments and account ids.
- `kind` and the limits are descriptive data, not capability: they never grant
  a scope.

### Agent trading: modes, caps and drafts (51.6)

Off by default. A token has no `agent_modes` row, or `mode = 'none'`, and then it
proposes and executes nothing: a `trade` scope and a mode are two separate
permissions, and neither grants the other. `server/crates/ocd/src/agent_trade.rs`
is the enforcement point; the broker path is `trading_api::submit`, extracted from
`POST /api/trading/orders`, so the owner's route and an agent's fall through the
same `authorize`/`enforce`/kill-switch/audit code.

| mode | what the agent may do |
|---|---|
| `none` | nothing (default) |
| `propose` | `order_propose` writes a draft; only a human executes it |
| `confirm` | the same draft, pushed to the owner for confirmation in the terminal or Telegram (51.7) |
| `auto` | `order_execute` places at once; `order_confirm` places its own drafts |

- `order_confirm` needs `auto`. In `confirm` mode the human confirms, so an agent
  calling `order_confirm` would be approving itself; the tool is not listed for
  that mode and the call is refused with `agent_mode`. 51.7 is the owner's
  surface and reads the same `order_drafts` rows.
- `order_execute` and `order_confirm` are money calls: both require an
  `idempotencyKey`. The key is scoped by user and token, remembered for one day
  in `agent_acceptances` (with a request fingerprint, so reusing it for another
  request is `idempotency_mismatch`), and the first answer is always
  `{accepted, status, id}`; the filled/rejected/cancelled outcome arrives as a
  trade event on the stream, never inside the accepted reply. `order_propose`
  does not need one, because it places nothing.
- A draft is a row (`migrations/0033_agent_trading.sql`), so it survives a
  restart. It carries `origin: agent:<token id>` and expires 900 s after it was
  written: a late `order_confirm` refuses with `draft_expired`, and every
  propose/confirm first sweeps the rows that died (`state = 'expired'`, so 51.7's
  list can trust the state). Execution claims the draft with one conditional
  `UPDATE … WHERE state = 'open' AND expires_at > now`, then places the order, so
  neither a double confirm nor a draft expiring between two statements can place
  twice; a broker error leaves `state = 'failed'` with the error in
  `result_json`.
  `order_cancel_draft` only touches this token's own open drafts, and a draft
  that belongs to another token or to an account the token cannot see is
  `not_found` (never a hint that it exists).
- Caps live on the same row and apply on top of every mode: `max_lots_per_order`,
  `max_open_lots` (open positions plus *working* orders), `symbols` (empty means
  any), `max_loss_per_day` (sum of `trades.net` closed since UTC midnight) and
  `max_orders_per_hour`. Each refuses with its own code (`max_lots`,
  `max_open_lots`, `symbol_not_allowed`, `daily_loss`, `hourly_orders`) so the
  client can say which one. The hourly cap is admission, not a count of finished
  rows: one conditional `UPDATE` on `orders_hour_count`/`orders_hour_start` takes
  a slot only if the hour has one left, the same shape as 51.5's quota, so
  parallel calls cannot both take the last slot. The slot is spent on the
  attempt; a broker error later in that call does not give it back. The caps
  check and the placement share one order lock (`agent_trade::ORDERS`), so two
  parallel calls cannot both fit the last open-lot slot; the lock is global —
  `ponytail:` per-account locks if a farm of agents ever needs the throughput.
- Everything else overrides the mode too: the 39.x kill switch (`kill_switch`),
  `accounts.trading_enabled` (`account_disabled`), and only a *simulated* account
  — paper, lab, or a demo adapter — may run `auto` (`auto_not_simulated`; the
  rule comes from `trading_api::simulated`, not from the account label). 51.9's
  typed account name is the owner's way through, not an agent's. `max_open_lots`
  on a non-paper account counts 0 open lots: the cap bounds paper/lab exposure.
- `/api` is not a second, weaker path: `POST /api/trading/orders` with a bearer
  token loads the token's mode and runs the same `guard` (mode and caps) under
  the order lock before `submit`, and `PATCH`/`DELETE`/close refuse unless the
  mode on that account is `auto` (`agent_mode`). The MCP surface is the one with
  drafts and per-tool visibility.
- Deleting an account deletes its `agent_modes` rows and drafts, like revoking a
  token does, so no mode outlives the row it names.
- Every attempt is audited: a refusal by the MCP layer as `mcp.call` with
  `result: "error"`, a placement as `trade.place` with `actor: "agent:<id>"`, the
  account and the symbol/lots/key; a draft tool's call names the account of the
  draft even though its arguments carry only the id. Revoking the token deletes
  its `agent_modes` rows and its drafts, so a revoked agent leaves no permission
  and no draft the owner could still confirm later. `tools/list` hides the four order tools until
  the token has a mode row on some account, and hides `order_confirm`/
  `order_execute` unless that mode is `auto`, so a `propose` agent sees only the
  draft tools.
- Modes and caps are rows, not Settings fields yet: 51.8 adds the agent editor
  and this document's table becomes its default. Until then `tests/agent_trading.rs`
  writes the row the way the UI will.

### The owner's side of a draft (51.7)

`GET /api/trading/drafts` lists the rows a `propose` or `confirm` agent left,
oldest expiry first, after sweeping the dead ones, so every state the UI sees is
`open`. It is session-only: a bearer token gets `401`, because confirming is the
owner's act. Each row carries the account label, `origin: agent:<token id>`,
symbol/side/kind/lots, entry/stop/take, the agent's note and the risk.

Risk is computed on the entry the draft would fill at — its own limit price, else
the newest mid — times lots and the symbol's tick value, as `riskMoney`; the same
number over the account's equity is `riskPercent`. No stop, no quote or no
contract spec means `null`, never a guess.

`POST /api/trading/drafts/{id}/confirm` places the draft; `…/reject` writes
`state = 'rejected'` and places nothing. Both need the session, the account in
`X-OCD-Account` to be the draft's, and they reuse 51.6's `order_drafts` row:

- The simulated-account rule and the `auto`≠`live` rule do not apply — a human
  is the gate, and `confirm` mode exists for exactly that. The caps and their
  reasons still do (`guard_owner`), and the caps check shares
  `agent_trade::ORDERS` with the placement. A mode of `none` (the owner's pause)
  refuses the confirmation with `agent_mode`, including drafts written before the
  pause; `propose` and `confirm` both confirm from this sheet.
- `max_open_lots` on a live account is a refusal, not a 0: the owner's working
  orders live in the adapter, not the paper broker, so the exposure cannot be
  measured here and the cap cannot be enforced (`max_open_lots`). The other four
  caps read rows and hold on every account.
- Expiry and the single-claim `UPDATE` are the ones 51.6 wrote, so a double
  confirm, a draft that died between two statements, or a draft that expired
  while the sheet was open all place nothing. `draft_expired` and
  `draft_not_open` stay distinct.
- A live or prop account needs the unlock (`locked` comes from the same
  `trading_api::authorize` the owner's order route uses); a paper account does
  not. The terminal catches `locked` and opens the PIN dialog, then retries once.
A wrong PIN (`POST /api/trading/unlock` or a change with the wrong `currentPin`)
is `403 wrong_pin`; five wrong attempts in ten minutes is `429
too_many_attempts`. Only `401` means the session itself is gone, so the UI
never drops to the login page over a mistyped PIN.
- The order is audited as the agent's (`trade.place`, `actor: agent:<id>`); the
  confirmation itself is `draft.confirm` with the owner's actor and
  `channel: "terminal"` or `"telegram"`, and a rejection is `draft.reject`.

The terminal side is the Settings dialog's third tab (`Drafts`) in
`src/ocd/TradingGuard.tsx`: a list with the risk and a countdown, and a sheet
with entry/stop/take/size/risk/note and Confirm/Reject. `draftsApi` in
`src/ocd/trading.ts` is the only fetch layer; it polls every 15 s while the tab
is open.

Telegram is the second channel for `confirm` mode only. `propose` sends nothing:
that mode is the terminal's. A `confirm` draft spawns one `sendMessage`; on a
simulated account it carries a Confirm/Reject inline keyboard. The poll loop in
`notifier::spawn` long-polls `getUpdates` (`timeout=25`,
`allowed_updates=["callback_query"]`) and answers a callback **only** when the
update carries a chat id equal to `TELEGRAM_CHAT_ID` — a missing `message` is a
refusal, not a pass. Confirming from a button is allowed only on a simulated
account: a bot button cannot type the PIN a live account needs, so a live draft
is sent as text ("confirm in the terminal") with no buttons, and the callback
refuses anyway. The button's answer is a fixed string; the detail goes to the
log. A lost prompt is not retried; the draft is still in the list.

### Reconciliation (57.2)

`crates/ocd/src/reconcile.rs`. The ledger is written from the events the
terminal saw; a position opened or closed by hand at the venue never passes
through that path, and a ledger row can outlive the position it describes. The
scan compares the two sides and keeps every difference until it is chosen.

- `GET /api/trading/reconciliation` — the open differences of the account in
  `x-ocd-account`, through the same authorisation as the other trading routes.
  `kind` is `position_not_in_ledger` (the venue holds it, the ledger does
  not), `ledger_not_at_broker` (the ledger holds it, the venue does not) or
  `stuck_order` (a working order open longer than `OCD_STUCK_ORDER_SECS`,
  default 3600).
- `POST /api/trading/reconciliation/{id} {choice}` — a token's agent mode gates
  it like a placement, and the choice is audited as `reconciliation`.
  `adopt` applies to a `position_not_in_ledger` only: the position becomes a
  journaled trade at its own entry, never a duplicate, and an entry the journal
  already holds is refused with `nothing_to_adopt`. `ignore` keeps the ledger.
  `cancel` applies to a `stuck_order` only and runs the cancel route's own
  path: the broker's state is saved and its events join the journal. A
  resolved difference is not listed again.
- The scan runs once at start and then every `OCD_RECONCILE_SECS` (default
  900; 0 turns it off). Only paper accounts are read: a real account has no
  readable snapshot until its order session is held open (57.4), and it is
  excluded by the query rather than guessed at.
- The venue side is the account's broker, the ledger side is `trades` where
  `source = 'broker'` and `status = 'open'`. `entry_avg` is stored in ticks and
  is multiplied by `tick_size` for the comparison, so both sides are prices. A
  manual trade has no `external_ref` and is never a difference.

### The connection page and the conformance run (51.8)

Settings → Agents (`TokensTab` in `src/ocd/TradingGuard.tsx`) is the connection
page: the MCP URL, a copy button, and snippets for each harness, with the token
left as a placeholder — the value is shown once, right after creation, and
never stored in the page.

The token creator now writes the 51.6 trading mode and caps as well. `POST
/api/api-tokens` takes `mode` (`none`/`propose`/`confirm`/`auto`) plus
`maxOpenLots`, `maxLossPerDay` and `maxOrdersPerHour`, and inserts one
`agent_modes` row per `allowedAccounts` entry — a mode is per account, so the
owner must name the accounts when the mode is not `none`. `auto` is refused for
any account that is not simulated, with the same `trading_api::simulated` rule
51.6 uses for orders. `GET /api/api-tokens` returns each token's `modes`, so the
list shows `account: mode` next to its caps. Token-level `maxLots` and `symbols`
stay on the token; the per-order, per-day and per-hour caps live on the mode row.

`server/crates/ocd/tests/mcp_conformance.rs` is the conformance run: it seeds a
database, binds a real `TcpListener`, serves `ocd::app(state)` and drives the
MCP endpoint over HTTP with a scripted client. It checks `initialize`,
compares every row of `tools/list` with `capabilities::all()` — name, title,
description, input schema and the annotations derived from `effect` — and checks
each row's output-schema builder separately (`tools/list` carries none, 51.1).
It calls every registered tool with well-formed arguments and fails on an empty
reply, reads every listed resource, gets every prompt, and asserts an unknown
tool is a JSON-RPC error. The same test owns `docs/mcp-conformance.md`: one row
per tool with the reply size and a **`ceil(bytes / 4)` estimate** of its token
cost. Rust has no `tiktoken`, so 48.4's exact counts are not reproduced by the
gate; the estimate is labelled as such in the report. The test compares the
generated report with the file and fails on any change, so a size regression is
a red gate rather than a silent rewrite; regenerate with
`UPDATE_MCP_CONFORMANCE=1 cargo test -p ocd --test mcp_conformance`.

### Driving the terminal from MCP (51.9)

Three tools act on the connected tab, not on the database: `ui_state` returns
what it shows (symbol, timeframe, layout, placed indicators, drawings, visible
range, replay state), `ui_command` runs one command of the terminal's own
registry in it, and `ui_screenshot` returns its PNG. All three need the separate
`ui` scope; `read` does not include them, and `tools/list` hides them from a
token without it.

`src/ui_bridge.rs` is the transport. `UiHub` mirrors 42.9's `CaptureHub`: one
registration per `/ws` socket, a request goes to the tab that was active most
recently, and the frame is `{"t":"ui","id":N,"op":…,"params":…}`. The tab answers
`{"t":"ui_result","id":N,"ok":true,"result":…}` or `ok:false` with an
`{code,message}`, which `ws.rs` hands to the waiting call. No connected tab is
`no_ui_session` — nothing is queued, because a command without a view has no
meaning — and ten seconds without an answer is `ui_timeout`.

The registry is `capabilities::browser_all()`: one row per command (open a
symbol, set a timeframe, add/remove an indicator, add/move/remove a drawing,
apply a template, drive replay, create an alert, screenshot, and the position
and risk-bar actions), each with `side: browser` and scope `ui`. The browser
implements the id in `src/ocd/ui-bridge.ts` (pure dispatch, tested), `sync.ts`
carries the frames, and `UiBridge.tsx` maps each id to the same terminal action
the menu calls. A drawing or alert line an agent creates carries
`origin: agent:<label>` and is removed through the ordinary drawing list; the
tab refuses to move or remove a drawing another agent or the owner made.

Money commands (`trade.market`, `trade.limit`, `trade.cancel`, `trade.close`,
`trade.closeHalf`, `trade.closeAll`, `trade.breakeven`, `trade.cancelOrder`)
require `accountId` and run `agent_trade::guard_ui` before anything is relayed:
the token must have a mode other than `none` on that account, the owner's
per-account `agent_modes.ui_money` switch must be on, and the 51.6 caps, kill
switch and account state pass through the same `guard_caps` as `order_*`, with
the same refusal codes, under `agent_trade::ORDERS`. It runs as the owner's own
path (`needed = "owner"`), so a live account with `max_open_lots` set is refused
rather than measured from the paper broker, and the simulated-only `auto` rule
does not apply to arming. The owner still submits the armed order with the risk
bar. A position command also refuses when the panel's selected row belongs to a
different account than the gated one (`account_mismatch`), so a mode on one
account cannot close a position on another. Because these commands arm a view
rather than name an order, `symbol_not_allowed` is enforced on the order path;
`max_lots` applies when the command names a size (`trade.close` with `lots`) and
the per-hour, daily-loss, open-lots, kill-switch and account checks always run.

The switch itself is the owner's: `POST /api/trading/agents/{id}/ui-money`
`{accountId, enabled}` is session-only and needs unlocked trading (`locked`);
enabling it for a live (non-simulated) account also needs the exact account label
and the PIN, checked by `trading::check_pin`. It writes `agent_modes.ui_money`
and audits `agent.ui_money`. There is no MCP tool for it, so an agent cannot
widen its own permission. Settings → Agents shows the switch per account row.

`ui_screenshot` renders the view the tab is showing; a given symbol/timeframe is
not rendered off-screen by this tool.

### Harness snippets (51.11)

`src/ocd/harness-snippets.json` is the single source for the connection page
and for the conformance test. Each entry carries the exact `headers` a real
client sends, a display `snippet` (a JSON object or a shell/markdown string
with `{url}`) and a one-paragraph `note`. `harnessSnippets(url)` in
`src/ocd/harness-snippets.ts` substitutes `{url}`; the token stays a
placeholder.

| Harness | File and shape |
|---|---|
| opencode v2 | `opencode.json`, `mcp.servers.opencharts`: `type: "remote"`, `url`, `oauth: false`, `headers.Authorization: "Bearer {env:OCD_MCP_TOKEN}"` |
| Kilo Code | `kilo.jsonc`, `mcp.opencharts`: `type: "remote"`, `url`, `enabled: true`, `headers.Authorization` |
| Claude Code | `claude mcp add --transport http opencharts <url> --header "Authorization: Bearer <token>"` |
| Claude Desktop | `mcpServers` with `npx -y mcp-remote <url> --header …` |
| Any client | `curl` with the bearer header |
| AGENTS.md | a project block: the tools, the six prompts, "propose, do not execute unless the mode says so" |

The opencode layout was checked against the installed v2.5 (`opencode mcp
list` reads `mcp.servers`; a server directly under `mcp` is the v1 file). Kilo
reads `{env:...}` in both `kilo.jsonc` and its CLI, so neither file needs the
token written down. Snippets never hold a token: the vitest asserts every
entry has a placeholder and no long opaque bearer.

The same JSON drives the conformance run: `mcp_conformance.rs` sends
`tools/list` once with the opencode headers and once with the Kilo headers,
after asserting the nested header object in each snippet equals the tested
map. That is a plain HTTP request, not the harness program.

Whatever a harness does, the server is the authority: scopes, per-account
modes and caps are checked on every call, so a client-side "always allow"
widens nothing, and every call carries the agent's token, so the audit names
it. The page's TLS paragraph covers the self-signed certificate case — install
the box's CA on the agent's machine, or use the public host, or run the agent
on the box and use `http://127.0.0.1:8787/mcp`.

### The headless CLI (51.10)

`ocd-cli` is a thin client of `POST /mcp`: `run --cmd <name> --params <json>`
calls one capability and prints the command's own JSON, `batch <file>` takes a
JSON array of `{"cmd","params"}` and prints one line per entry, stopping at the
first failure with its one-based index, and `mcp` is a stdio MCP server that
forwards every line to the box. There is no second copy of the registry or of
any command logic in the binary; `crates/ocd-cli/src/client.rs` only moves
JSON-RPC.

The box is `OCD_CLI_URL` (default `http://127.0.0.1:8787`) and the token is
`OCD_CLI_TOKEN`; `--url` and `--token` override both. The token carries the
scopes of the commands used, so a `read` token can run `stats_describe` and
nothing that writes. `batch` is the scripting shape: a saved-view capture or a
lab session is a list of registry calls, not a shell script.

The gate is `crates/ocd-cli/tests/cli.rs`: it binds `ocd::app` on a socket,
mints a token the way the owner does, then drives the compiled binary.
`run stats_describe` must print the same JSON as `tools/call` over HTTP; a
batch with a bad command must stop at index 2 and leave one line on stdout;
`mcp` must answer `initialize`, list exactly the `x-ocd-tools` registry, and
call a tool through the proxy. The proxy is the same transport code the binary
uses, so the 51.8 conformance run holds through it.

### MCP prompts (51.3)

`server/crates/ocd/src/mcp_prompts.rs` holds six prompts, each a function from
arguments to one user message: `review_trade(trade_id)`,
`weekly_review(account?)`, `session_stats(symbol, from, to)`,
`explain_loss_streak`, `build_indicator(idea)` and `lab_report(lab_id)`.

- A prompt has a scope (`read` or `journal`), and `prompts/list` filters on it,
  so a `read` token is offered only `session_stats` and `build_indicator`; a
  `prompts/get` above the scope is refused with `-32001`. A prompt can only
  name tools and resources its scope already allows.
- `prompts/get` validates required arguments (`-32602` names the missing one)
  and returns `{description, messages:[{role:"user", content:{type:"text"}}]}`,
  ready to send. Optional arguments default to "all" or empty.
- `build_indicator` reads `ocd://docs/indicator-sdk`, a concrete markdown
  resource holding the plugin contract (data plus one pure `compute`, params as
  the settings contract, seconds for time, primitives for boxes). It is listed
  in `resources/list` for a `read` token.
- The prompts are text, not code: they tell the client which tool to call and
  what to answer, and every number still comes from a tool result.

### Self-describing statistics (51.4)

`server/crates/ocd/src/stats_registry.rs` adds three tools:

- `stats_describe` (`read`) returns what the two statistics engines understand:
  for `stats_query` the dimensions (`session_hour` needs a session, then
  `clock_hour`, `weekday`, `month`, `day`, `symbol`), the primitive metrics and
  what each measures, the units (including the pip convention), the
  aggregates and the filters, plus `limits.cells`; for `journal_stats` the
  `group_by` values, the measure names and the filters. The lists are arrays in
  the module and a unit test compares them with `Metric::NAMES`,
  `Unit::NAMES`, `Aggregate::NAMES`, `journal_api::GROUPS` and the serialised
  `journal_stats::Stats` keys, so they cannot drift.
- `metric_define` (`journal`) stores a named metric: a measure over the
  existing primitives, `{metric, unit, aggregates}`, with a description. The
  same `Metric::parse`/`Unit::parse`/`Aggregate::parse` that validate a query
  validate it, so an invalid expression fails with the query's own message. The
  name must be an identifier and cannot shadow a primitive, so resolution is
  unambiguous. `stats_query` accepts the name in `metric`; an explicit `unit`
  or `aggregates` still wins, otherwise the named metric's are used. No new
  code is needed per question; only a genuinely new primitive (a measure over
  raw data) is one function in `oc_core::stats`.
- `stats_saved` (`journal`) stores, lists, runs and removes named
  `stats_query` bodies (`london_open_volatility`). A body is validated by
  `stats::spec_of` — the function the query itself uses — before it is stored,
  including the symbol universe and the session ids, so a typo fails at save
  time; a symbol or session removed later fails at run time with the same clear
  error a direct query gives. `action: "run"` executes it through the same
  budget and returns the report with `saved` naming it.

A metric or saved query is a row, never SQL: the only strings stored are enum
values that the parsers accept, and the identifier check refuses spaces,
semicolons and a leading digit. Nothing in the table is interpolated into a
statement.

## Alert engine

Source of truth for line alerts is the drawing itself (`alertEnabled` on a
`DrawingLine`). There is no separate alert table to drift out of sync; the
engine rebuilds its in-memory index whenever an `oc_drawings_*` key changes.

On every tick for a symbol: `mid = (bid+ask)/2`, run
`oc_core::alerts::detect_events(drawings, prev_mid, mid, now, &mut fired_at)`
— the same function as `detectEvents` in
`src/lib/chart-plugins/drawing-tools/line-alerts.ts`, same 30 s cooldown.
Horizontal and sloped lines fire `crossUp`/`crossDown`; channels and
rectangles fire `enter`/`leave` when the mid crosses their price band (their
time anchors bound the band). `alertCondition` narrows one drawing; absent
keeps the base line behaviour. `detect_crossings` remains the line-only
wrapper over the same detector.
Fired alerts are written to `alert_events` (with `condition`), pushed to `/ws`,
and handed to the notifier. `fired_at` is persisted so a restart does not
re-fire. Deleting a drawing whose alert is armed asks the owner first, in the
UI, whether to delete the alert with it or detach it: a detached alert keeps
the same drawing record (`hidden: true`, `detached: true`) and stays armed
without a visible drawing.

Indicator alerts (`IndicatorAlert` on indicator instances) need the indicator
computed server-side; they come after the line alerts, one indicator at a time,
each through a fixture.

## Notifier

Trait `Notifier { async fn send(&self, n: &Notification) -> Result<()> }`,
implementations: Telegram first, Web Push second; every configured channel
receives every alert. The alert's own message is the text when the drawing has
one; otherwise the server builds it with the instrument's price precision.
Retries with backoff on network errors and 5xx, honours `retry_after` on 429,
never retries other 4xx, and keeps a per-symbol rate limit that only counts
delivered messages, so a whipsaw does not flood the chat.

Message: `EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK` plus a link to
`OCD_PUBLIC_URL/?symbol=EURUSD`.

## Outbound proxies (66.1, 66.2)

`proxies(id, owner, name, kind, host, port, username, password_ref, created_at)`
holds the profiles; `kind` is `http` (CONNECT), `socks5` (this box resolves the
name) or `socks5h` (the proxy does, so no DNS leak). The password goes to the
secret store and never appears in a response, an audit row, a log line or an
`ALL_PROXY` URL echo: `ProxyView` carries `hasPassword` only. A password with no
username is refused at write time, because the handshake would never send it.
`POST /api/proxies/{id}/test` runs the terminal's own handshake to a host the
owner names — never a third-party "what is my address" service — and reports
`{ok, ms, detail|error, errorClass}` with `connect`, `auth`, `timeout`, `dns`,
`proxy` or `http`. Mutations and the test are session-only: a bearer token may
trade, it may not point the box at a proxy and probe ports.

`server/crates/ocd/src/net.rs` is the only place an outbound client is built
(CI runs `npm run check:outbound` to keep it that way). `net::route(&state,
Some(row))` reads `sources.proxy_id` or `accounts.proxy_id`: `NULL` takes the
global default, `direct` means no proxy, anything else is a profile. The global
default lives in kv `oc_proxy` (`{"default": "<id>|direct", "noProxy": "..."}`)
and is seeded once from `ALL_PROXY`/`NO_PROXY`, like the other environment
seeds; the seeded profile appears under the name `ALL_PROXY` and is editable.
A named profile that no longer exists, an unreadable `proxy_id` column or a
corrupt settings row makes the route *fail*, never fall back to a direct
connection: a silent change of exit address is an account risk of its own. A
direct route also turns reqwest's environment proxy sniffing off, so `direct`
means direct even when `ALL_PROXY` is set in the shell. `Route::websocket` dials the tunnel first and starts TLS on top of it, so
the certificate is checked against the real host rather than the proxy. The
calendar, the notifier, Web Push, the OAuth exchange and the heartbeat have no
row and take the global default; a source's REST client, price stream, WebSocket
and cTrader session take that row's route. A client captures its route when it
is built: changing a source's `proxyId` restarts that feed (the poll fingerprint
includes it), while editing a profile or the global default takes effect on that
feed's next restart.

### Tunnelled raw connections (66.3)

The cTrader feed is JSON over a WebSocket, but the dial underneath is the raw
one: `net::Route::open(host, port)` returns the tunnelled TCP socket (direct,
HTTP CONNECT or SOCKS5) and `Route::websocket_with(url, connector)` starts TLS
**on that socket** for `wss`, so the certificate is checked against the host in
the URL, never the proxy's address. `websocket()` is the same call with the
default roots; `websocket_with` takes a `Connector` for a caller that ships its
own trust store (the tests, or a venue that pins a CA); a direct route keeps
that connector too. The handshake — TLS and the WebSocket upgrade — is bounded
to 20 s, the socket that follows is not. A later raw protocol wraps the `open`
socket the same way.

`tests/tunnel_tls.rs` serves a self-signed certificate for `localhost` over
TLS and reaches it through a local CONNECT proxy and a local SOCKS5 proxy; the
URL names a port nothing listens on and the proxies dial the real server
instead, so a direct dial cannot pass the test. The same URL with no tunnel
fails, and a URL host the certificate does not carry is refused after the
tunnel is up (the server records no upgrade). The certificate and key are test
fixtures under `tests/fixtures/tls/`, not secrets.

### Failure policy and status (66.4)

A dial the proxy refuses never becomes a direct connection: `Route::open`
returns the failure, and the supervisor records it. `ProxyHealth` (in memory)
keeps the class of the last failure per source or account row; the pricing
loop and the instrument refresh write it to `sources.status = 'proxy_error'`
and `sources.status_detail` (the class: `connect`, `auth`, `timeout`, `dns`,
`proxy`, `http`), so the row does not look like a venue fault. A successful
dial clears both the health entry and, on the next connect, the row's
`proxy_error`: a stale error would hide the recovery. Reconnect keeps the
normal capped backoff from `pricing::Backoff`, and the source-outage
notification of 53.5 appends `(proxy <class> failed)` to its message. The
heartbeat GET itself stays a box-liveness ping; a single feed's proxy is not a
dead box, so it does not mark the dead-man's-switch failed.

`fallback_direct` on `sources` (and on `accounts`, for 66.5) is off by
default. When a row sets it, a failed tunnel is logged and the dial is retried
directly; the failure stays in `ProxyHealth` and on the row, so the owner sees
a broken proxy while the feed runs. The HTTP client follows the same rule: a
client built for a row with a recorded failure and the flag set goes direct.
A missing profile is not a failing proxy: it fails closed with or without the
flag, because a deleted route is a configuration error, not a dead hop. The
OANDA price stream is a reqwest stream and rebuilds its client on every dial,
so it re-probes the proxy on each reconnect and takes the fallback from the
second attempt; a REST-only row keeps the client it was wired with, so its
direct fallback lasts until its services restart (the row still says
`proxy_error`). A stored `proxy_id` of `""` is a direct route in the label and
in the feed alike.
The Sources page shows the route each row resolves to (`direct`, a profile, or
`global default — name`), the error class, and the last owner-run test of the
profile (`proxies.last_test_at` / `last_test_error`, written by
`POST /api/proxies/{id}/test`).

`tests/proxy_failure.rs` pins it: a proxy that carries the first tunnel and
then dies leaves the client at EOF, the reconnect fails on the proxy while the
target sees exactly one connection (no direct escape), the row says
`proxy_error` with the class, and a row with the fallback reaches the target
directly while the failure stays recorded.

### Route changes on an account (66.5)

`accounts.proxy_id` and `accounts.fallback_direct` are set through `PATCH
/api/accounts/{id}` (`proxyId`, `fallbackDirect`, and `pin`), never at
creation: an account row starts on the global default and every later change
goes through the same gate. `proxyId` follows the source rules — omitted
keeps, `""` the global default, `"direct"` no proxy, else a checked profile
id. The change is session-only (a bearer token may trade, it may not move an
account to another exit address). When the account is not simulated — a live
broker — the request needs `pin`, checked by the same `trading::check_pin` as
the unlock, with the same failure window; a wrong PIN is `403 wrong_pin`, not a
lost session; a patch that replaces the credential
*under an existing route* is gated the same way, because set-while-demo then
swap-the-pair is the same change in two steps. A refused PIN writes an
`account.route_denied` audit row and leaves the account untouched. The audit
row (`account.update`) carries the resulting `proxyId` and `fallbackDirect`;
never the password, the credential or the PIN. A label-only patch stays
ungated. `AccountView` reports `proxyId`, `fallbackDirect`, `proxyName` and
`proxyUsed`, so the Accounts tab shows the route and edits it.

The UI shows the warning in plain words beside the editor: a changed
connection address can be a rule matter for some firms, and using a proxy to
get around a regional restriction may break the provider's own terms, which
the terminal neither checks nor decides. `docs/PROXY.md` is the owner-facing
page: profile fields, routing and failure rules, a worked example, the
paragraph on local proxy clients (mihomo, xray: the terminal does not install,
configure or start one), and what is logged. `tests/proxies.rs` parses the
page's JSON example and creates it on the real endpoint, so the doc cannot
drift from the schema.

## Browser e2e against the fixture feed

`server/crates/ocd/src/fixture.rs` is a `MarketSource` + `PriceSource` with
two FX pairs and BTCUSD, deterministic bars and a sawtooth tick. It is off
unless `OCD_FIXTURE_FEED=1`, and when on it replaces the venue list wholesale,
so a stray registry row cannot open a socket. `playwright.ocd.config.ts` starts
`ocd` with that flag plus a fresh temporary data directory, master key and a
per-run password supplied only through the test environment. It runs the Vite
dev server with `VITE_OCD=1` and proxies `/api`/`/ws` to it (Host preserved:
the login guard rejects a mismatched Origin). `e2e/ocd.spec.ts` then drives
the real terminal: typed and autofilled login, chart paint, settings tabs and
the same hub from the top bar or chart menu, a source with an empty secret on
reopen, an indicator across a reload, paper orders (including BTCUSD), a
trading-off ticket, the Accounts tab, the journal, and a drawing alert that
arrives on `/ws`; any `console.error` on the page fails the test.
`npm run e2e:ocd` builds `ocd` first; the gate and CI run it with no retries.

## Remote access

The box is reachable over ZeroTier. Web Push and service workers need a secure
context the phone trusts; a self-signed certificate is not enough. Two ways,
owner's choice, done by the owner:

1. **Own domain + DNS-01.** An `A` record pointing at the ZeroTier IP (private
   address, resolves for anyone, reachable only inside the overlay) and a
   Let's Encrypt certificate issued through the DNS-01 challenge, which needs
   no inbound port. Works on every device with no setup on the phone.
2. **Local CA.** Generate a CA, sign the nginx certificate with it, install the
   CA on each device (Android: user CA; iOS: profile + full trust). No domain,
   more fiddly per device.

`OCD_PUBLIC_URL` is that address, so notification links open the terminal.

## Out of scope for now

Tauri desktop/mobile shell, WASM `oc-core` in the browser replacing the TS
originals, a wgpu renderer, live trading. Each is possible later on top of
this layout; none is needed for sync, alerts and notifications.

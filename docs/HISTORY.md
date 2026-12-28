# History store

Design of 65.2: the deep-history store that sits beside the live archive
(`archive_candles`) and is read through one reader later (65.7, 65.11). It is
ordinary SQLite files on disk, not a new database engine and not the server's
main database.

## Files

One SQLite file per instrument and calendar year (UTC), under the history root
(`/data/history` on the box, `OCD_HISTORY_DIR` overrides it):

```text
/data/history/
  EURUSD-2024.sqlite
  EURUSD-2025.sqlite
  binance%3ABTCUSDT-2024.sqlite
  manifest.json
```

The symbol is percent-encoded into one safe path segment (`:` becomes `%3A`),
so an instrument id cannot escape the root. Files are small enough to
re-download or replace one year without touching the rest.

## Schema inside one file

```sql
CREATE TABLE meta (
  source           TEXT NOT NULL,
  venue            TEXT NOT NULL,
  symbol_in_source TEXT NOT NULL,
  price_side       TEXT NOT NULL,
  tf               TEXT NOT NULL,
  batch_id         TEXT PRIMARY KEY,
  imported_at      INTEGER NOT NULL,
  dataset_hash     TEXT NOT NULL
);

CREATE TABLE bars (
  ts       INTEGER NOT NULL,
  o        REAL NOT NULL,
  h        REAL NOT NULL,
  l        REAL NOT NULL,
  c        REAL NOT NULL,
  v        REAL NOT NULL,
  n_ticks  INTEGER NOT NULL,
  batch_id TEXT NOT NULL REFERENCES meta(batch_id)
             DEFERRABLE INITIALLY DEFERRED,
  PRIMARY KEY (batch_id, ts)
);
```

`batch_id` links each bar to its provenance row in `meta`. The primary key is
`(batch_id, ts)`, not `ts`: two sources that cover the same minute (for example
Dukascopy and cTrader) keep two rows, distinguished by their batch's `source`.
`dataset_hash` is SHA-256 over the canonical batch (symbol, year, source,
venue, symbol-in-source, price side, timeframe and the ascending bars; the
batch id and import time are not part of the data hash).

## Immutable batches

Batches are append-only. SQLite triggers reject `UPDATE` and `DELETE` on
`bars` and `meta`, and reject inserting another bar into a batch whose `meta`
row already exists. The writer inserts all bars and the `meta` row in one
transaction (meta last, so the closed-batch trigger allows the initial rows and
the deferred foreign key is checked at commit). There is no update or delete
API. To correct data, import a new batch or replace the whole symbol-year file;
the old batch inside a file is never rewritten.

## Manifest

`manifest.json` sits at the history root and is rewritten after every batch
write by scanning the `.sqlite` files on disk. It lists every file with its
byte size, SHA-256 of the file bytes, and coverage computed from the file
itself:

```json
{
  "version": 1,
  "files": [
    {
      "path": "EURUSD-2024.sqlite",
      "symbol": "EURUSD",
      "year": 2024,
      "sha256": "…",
      "bytes": 123456,
      "coverage": {
        "from": 1704067200,
        "to": 1735689540,
        "bars": 372000,
        "sources": ["dukascopy"]
      }
    }
  ]
}
```

The manifest is deterministic for unchanged files. It is the file list a
backup or a restore reads to know what history exists; the bar files themselves
stay out of the main database backup (65.10).

A crash or cancellation after the SQLite commit but before the manifest write
leaves the committed `.sqlite` file intact and the manifest stale. On restart
`reconcile_manifest()` rebuilds the manifest from the files (and every real
`history import` runs it first); `verify_manifest()` reports the mismatch
instead of blessing it, and neither path rewrites the data file or treats its
committed batches as foreign. New history files are built as
`<name>.sqlite.partial` and renamed to `.sqlite` only after commit; a cancelled
create removes the partial, and a valid committed partial left by a crash is
renamed back to its final name, while an uncommitted or malformed partial and a
stale `manifest.json.tmp` are removed.

## Size budget

The 65.1 report (`docs/spikes/history-sources.md`) records size per
instrument-year as `NOT MEASURED`: the vendor pages could not be read from the
planning box, so there is no measured vendor figure to quote. For the store
design the budget is therefore written as an explicit planning number:

**48 MiB per instrument-year** (M1 bars, one symbol).

Basis: a 24/5 FX year has about 374,400 minute bars; at roughly 70–90 bytes per
row including the primary-key index and page overhead, one million-row store
is about 30–35 MiB, leaving room for the batch metadata and future indexes.
This is a design ceiling, not a claim from 65.1; replace it with the measured
number once 65.4/65.1 has a real vendor download.

## Importer framework (65.3)

`ocd-cli history import` is the framework; no vendor importer is enabled yet.
Dukascopy is refused until 65.4 and the owner's terms are read; Databento is
out of plan (65.5 stays postponed). The local `fixture` source is for tests
and dry runs only.

```bash
ocd-cli history import \
  --source fixture --symbol EURUSD \
  --from 2024-01-01 --to 2024-01-03 \
  [--history-dir <dir>] [--fixture-dir <fixture-dir>] [--dry-run] \
  [--upload <user@host>] [--remote-dir <dir>]
```

- `--history-dir` defaults to `OCD_HISTORY_DIR`, then `/data/history`.
- `--fixture-dir` defaults to `OCD_HISTORY_FIXTURE_DIR`; a fixture day is
  `<fixture-dir>/<symbol>/<YYYY-MM-DD>.json`, an array of `bars` objects
  `{ts,o,h,l,c,v,n_ticks}`. It is deliberately not a real source.
- Days are UTC calendar days, inclusive of `--from` and `--to`. A day already
  present in the store for the same source is skipped before any request, and
  a committed day is one immutable batch with id
  `<source>:<symbol>:<YYYY-MM-DD>`. Re-running a completed range changes no
  file (not the SQLite file, manifest or log).
- The source declares a minimum `request_interval`; the runner waits before
  each day request so requests to one source are spaced by at least that
  interval.
- `--dry-run` calls only the source's `plan_day` (no download), prints each
  missing day and its estimated bytes, and writes nothing — no history file,
  manifest or log.
- A real import appends JSON Lines to `<history-root>/import.log`: one `day`
  entry per committed batch and one `run` summary with `days`, `bars`,
  `bytes` and the 64-hex `datasetHash` (the day's batch content hash and the
  aggregate hash of the run's imported days). The log carries only source
  metadata, counts and hashes; credential/key fields are never part of it and
  never printed.
- The command runs on the box against `/data/history`, or on the laptop
  against a local directory. With `--upload <user@host>`, the laptop streams
  each `.sqlite` file, then `import.log`, then `manifest.json` last through
  the user's own `ssh` to `--remote-dir` (default
  `OCD_CLI_HISTORY_REMOTE_DIR`, then `/data/history`), using a `.partial`
  rename so a partial upload never looks complete.

## Background download jobs (65.3a)

The same day importer runs as a server job; no real vendor source is enabled
yet, so it uses the `fixture` source (tests register a fake source through
`AppState::with_history_source`). The REST surface is `/api/history/jobs`:

- `GET /api/history/jobs` and `GET /api/history/jobs/{id}` / `.../log` — list,
  inspect and read the per-job import log (`read` scope).
- `POST /api/history/jobs` — create a pending job; `{ "dryRun": true }` returns
  the day plan and byte estimate without touching disk (`journal` scope).
- `POST /api/history/jobs/{id}/start|pause|resume|cancel` — one job runs at a
  time; pause finishes the current day and resume continues on the next day.
  Cancellation stops before the next day.
- Data is written one immutable day batch at a time through
  `history_import::write_day`, so the 65.2 root write lock and manifest stay
  single-sourced. The budget check (`OCD_HISTORY_BUDGET_BYTES`, default 5 GiB)
  runs under the same 65.2 root write lock as the batch write, using the
  day's plan and a conservative SQLite page/row floor, so a concurrent writer
  cannot slip between the check and the write; a day that would cross the
  budget stops the job (`stopped`) without writing it.
- A paid source (`HistorySource::costs_money`) additionally requires the `spend`
  token scope; no token has it by default. A journal token can still dry-run,
  so an MCP agent can estimate but cannot start a paid pull. The MCP tool
  `history_jobs` exposes the same actions and the same gate.

The CLI mirrors the routes: `ocd-cli history jobs list|get|log|dry-run|create|start|pause|resume|cancel`
with `--source --symbol --from --to [--dry-run] [--url --token]`.

## Reader, dataset kinds and the seam (65.7a, 65.7)

Each batch carries a dataset kind: `live_extendable` (a series with a live
counterpart, such as Dukascopy against cTrader/OANDA CFD) or `backtest_only`
(futures history from the one-off pull, never a live feed and never composited).
`GET /api/history/symbols` lists each series with its kind; `GET /api/history/read`
takes `symbol`, `tf`, `from`, `to`, `mode` (`single` by default, or `composite`),
optional `adjust`, and optional `source`. `composite` on a `backtest_only` series
is a clear `400 backtest_only`.

`single` reads one source from the history store and never mixes sources. If a
source was imported more than once under different batch ids, the newest batch
(then batch id) wins per minute; one source's minute is never counted twice.

`composite` reads older bars (`time < seam time`) from the history store and
newer bars (`time >= seam time`) from the live archive. The seam time is the
start of the live archive's complete range covering the request. The offset
between the sources is the signed close difference (history − live) measured on
the overlap starting at the seam, capped at five days. The reader returns the
median and 95th percentile offset, the overlap length and sample count. An
overlap shorter than one day or an offset above 1% of the live price produces a
warning and no adjustment. Adjustment is off by default; when requested on a
trusted overlap it shifts only the older history OHLC by the inverse median
offset in the returned bars — it is never written into the history SQLite files.
Bars are folded to the requested timeframe in UTC epoch buckets, so a DST shift
does not move a bucket.

## Consumers (65.11)

`POST /api/backtest/jobs` (and MCP `backtest_run`, which goes through the same
submit handler) accepts `config.history = {symbol, tf, from, to, mode?, source?,
adjust?}`. The runner loads M1 bars through `history_read` only, fills
`config.steps`/`stepSeconds`, and records `datasetHash` and `sources` on the
experiment record. The result hash ignores the history provenance fields, so
the same dataset reproduces the same result hash while changing the source
changes `datasetHash` and the recorded source names. The statistics endpoints
(`/api/stats/range`, `/api/stats/query`) obtain their M1 bars through the same
reader window helper, including the previous-close seed for true range; when
no history series exists the reader falls back to the live archive as a single
source.

## Quality report (65.9)

`GET /api/history/quality?symbol=&from=&to=[&source=&session=&holidays=]`
and the MCP resource `ocd://history/coverage` (template
`ocd://history/coverage/{symbol}`, name `history_coverage`) report per-series
coverage by UTC day against the session/1440-minute expectation, gaps longer
than 15 minutes (weekend and holiday closures are not gaps), price jumps above
5× the 14-bar ATR, and the history-vs-live overlap comparison: sample count,
return correlation, median signed close difference and p95 absolute
difference. A perfect copy of the source reports zero difference.

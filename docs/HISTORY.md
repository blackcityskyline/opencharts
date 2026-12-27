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

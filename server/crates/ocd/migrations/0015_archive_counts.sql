-- Per-symbol row count (docs/ROADMAP.md → 38.5).
--
-- `/api/archive/status` is polled by Settings → Data, and on the box a
-- `COUNT(*)` over 7.4 M index entries per symbol takes >1 s each, so the whole
-- status took 23 s. The writer keeps this counter instead; SQLite cannot count
-- a table in O(1) and no index makes it cheaper than one pass per symbol.
--
-- Seeded once from what is already stored; `write_m1` then adds the number of
-- bars that were not stored before (the caller only writes holes) and `purge`
-- removes the row.
CREATE TABLE IF NOT EXISTS archive_counts (
    source TEXT NOT NULL,
    symbol TEXT NOT NULL,
    rows INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source, symbol)
);

INSERT OR IGNORE INTO archive_counts (source, symbol, rows)
SELECT source, symbol, COUNT(*) FROM archive_candles GROUP BY source, symbol;

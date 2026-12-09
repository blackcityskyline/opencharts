-- Markers for one-off data repairs (docs/ROADMAP.md → 40.1).
--
-- A fresh database runs every migration before a single candle exists, so it is
-- marked `done` and the rebuild never fires. A database that already held rows
-- when this ran is marked `pending`; `Archive::rebuild_if_pending` wipes the
-- archive once at start and the normal start backfill refills it. The rows are
-- suspect because aa9a383 fixed instrument resolution and anything written
-- before it may hold another instrument's prices.
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

INSERT OR IGNORE INTO meta (key, value)
SELECT 'archive_rebuilt_after_id_fix',
       CASE WHEN EXISTS (SELECT 1 FROM archive_candles) THEN 'pending' ELSE 'done' END;

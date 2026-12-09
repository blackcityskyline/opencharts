-- Imported rows with no close-time column (docs/ROADMAP.md → 43.2): the trade
-- is closed, but the hold time is unknown. Never guess it from the open time.
ALTER TABLE trades ADD COLUMN close_time_unknown INTEGER NOT NULL DEFAULT 0;

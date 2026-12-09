-- Trade context (docs/ROADMAP.md → 42.4).
--
-- `pending_context` means the archive had a hole inside the trade's window, so
-- MAE/MFE are unknown (NULL) and the trade must be recomputed once the hole is
-- filled. `accounts.timezone` decides the weekday the journal shows; UTC is a
-- safe default for rows that predate it.
ALTER TABLE trades ADD COLUMN pending_context INTEGER NOT NULL DEFAULT 0;
ALTER TABLE accounts ADD COLUMN timezone TEXT NOT NULL DEFAULT 'UTC';

-- Per-user secret keys (docs/ROADMAP.md → 69.7, design test 5).
--
-- 0 = the row is encrypted with the master key directly (every row written
-- before this step); 1 = with the key derived for the row's `user_id`. The
-- column makes the re-key idempotent and reversible: a deploy that must be
-- undone runs the other direction and bumps nothing else.
ALTER TABLE secrets ADD COLUMN key_version INTEGER NOT NULL DEFAULT 0;

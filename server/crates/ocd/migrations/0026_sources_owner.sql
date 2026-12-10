-- Who owns a source row (docs/ROADMAP.md → 50.7).
--
-- There is one user today (`OCD_OWNER`, default `owner`), so every row is his.
-- The column exists now and every query filters by it, so adding real users
-- later is a login change, not a data migration. The default also backfills
-- the rows written before this migration.
ALTER TABLE sources ADD COLUMN owner TEXT NOT NULL DEFAULT 'owner';

CREATE INDEX IF NOT EXISTS sources_owner ON sources (owner, kind);

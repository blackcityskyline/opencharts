-- A delete keeps the row as a tombstone so `rev` never goes backwards when the
-- key is recreated; clients use `rev` as a compare-and-set token.
ALTER TABLE kv ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS kv_live ON kv (deleted, key);

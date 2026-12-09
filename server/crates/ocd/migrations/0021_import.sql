-- Journal CSV import (docs/ROADMAP.md → 42.13).
--
-- `import_presets` remembers a column mapping per file shape (the header row).
-- `import_rows` is the idempotency ledger: one row per imported source row,
-- keyed by the account and the hash of the row's canonical fields. Importing
-- the same file twice therefore adds nothing.
CREATE TABLE IF NOT EXISTS import_presets (
    shape TEXT PRIMARY KEY,
    mapping TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS import_rows (
    account_id TEXT NOT NULL DEFAULT '',
    hash TEXT NOT NULL,
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    imported_at INTEGER NOT NULL,
    PRIMARY KEY (account_id, hash)
);

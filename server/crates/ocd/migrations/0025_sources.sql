-- The data-source registry (docs/ROADMAP.md → 50.4).
--
-- A row is what the terminal shows in Settings → Data sources: one venue or
-- account, enabled or not, with a pointer to an encrypted credential. The
-- credential itself is a JSON object in `secrets` (39.1); this table never
-- holds a key. `status` is last-known state (`new`, `ok`, `auth failed`,
-- `unreachable`), written by the feeds.
CREATE TABLE IF NOT EXISTS sources (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    environment TEXT NOT NULL DEFAULT '',
    enabled INTEGER NOT NULL DEFAULT 1,
    secret_id TEXT,
    status TEXT NOT NULL DEFAULT 'new',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- Two OANDA rows with the same label would make `oanda.<label>:` symbols
-- ambiguous, so a label is unique within its kind.
CREATE UNIQUE INDEX IF NOT EXISTS sources_kind_label ON sources (kind, label);

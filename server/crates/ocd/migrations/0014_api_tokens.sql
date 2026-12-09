-- Scoped API tokens (docs/ROADMAP.md → 39.5). Only the SHA-256 of the token
-- is stored; the plaintext is returned once, at creation. `scopes` and
-- `symbols` are JSON arrays. A `trade` token must carry `max_lots` and a
-- non-empty symbol list.
CREATE TABLE IF NOT EXISTS api_tokens (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    prefix TEXT NOT NULL,
    hash TEXT NOT NULL UNIQUE,
    scopes TEXT NOT NULL,
    max_lots REAL,
    symbols TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
);

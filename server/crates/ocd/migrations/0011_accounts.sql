-- Trading-platform accounts (docs/ROADMAP.md → 39.2). The credential is not
-- here: `secret_id` points at the encrypted row in `secrets` (39.1). Live
-- accounts start with trading off and only 39.3 lets a session turn it on.
CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    platform TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('demo', 'live', 'prop')),
    group_name TEXT NOT NULL DEFAULT '',
    tags TEXT NOT NULL DEFAULT '[]',
    policy_note TEXT NOT NULL DEFAULT '',
    secret_id TEXT REFERENCES secrets(id),
    trading_enabled INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

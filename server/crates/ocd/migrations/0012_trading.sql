-- Trading protection (docs/ROADMAP.md → 39.3). One row of global state: the
-- argon2id PIN hash and the kill switch. Unlock tokens are separate rows so a
-- kill can revoke all of them in one statement.
CREATE TABLE IF NOT EXISTS trading_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    pin_hash TEXT,
    kill_switch INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

INSERT OR IGNORE INTO trading_state (id, pin_hash, kill_switch, updated_at)
VALUES (1, NULL, 0, 0);

CREATE TABLE IF NOT EXISTS unlock_tokens (
    token TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    seen_at INTEGER NOT NULL
);

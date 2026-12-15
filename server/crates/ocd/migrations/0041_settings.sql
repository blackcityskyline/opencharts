-- Synced settings documents (docs/design/ACCOUNTS.md, ROADMAP 69.4): one
-- JSON document per namespace per user, versioned by `rev` for the 409
-- stale_rev conflict path. A deleted namespace keeps a tombstone row so its
-- rev never rolls back into a later writer's hands.
CREATE TABLE IF NOT EXISTS settings (
    user_id INTEGER NOT NULL REFERENCES users(id),
    ns TEXT NOT NULL,
    rev INTEGER NOT NULL,
    doc TEXT NOT NULL DEFAULT '',
    deleted INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, ns)
);

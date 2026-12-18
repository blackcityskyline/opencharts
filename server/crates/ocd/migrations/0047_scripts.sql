-- One script model on the server (ROADMAP 73.1): scripts and their numbered,
-- immutable versions. Every row carries `user_id` (69.x), queries are scoped
-- by it, and a save names the version it was made from so a stale writer gets
-- 409 instead of overwriting. `applied_version` is the pointer live charts
-- and alerts run; `label` names a version so pruning keeps it.
CREATE TABLE IF NOT EXISTS scripts (
    id TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'indicator',
    applied_version INTEGER,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, id)
);

CREATE TABLE IF NOT EXISTS script_versions (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    script_id TEXT NOT NULL,
    number INTEGER NOT NULL,
    source TEXT NOT NULL,
    message TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL,
    parent INTEGER,
    sha256 TEXT NOT NULL,
    label TEXT,
    created_at INTEGER NOT NULL,
    FOREIGN KEY (user_id, script_id) REFERENCES scripts(user_id, id) ON DELETE CASCADE,
    UNIQUE (user_id, script_id, number)
);

CREATE INDEX IF NOT EXISTS scripts_user ON scripts (user_id, created_at);
CREATE INDEX IF NOT EXISTS script_versions_script ON script_versions (user_id, script_id, number DESC);
CREATE INDEX IF NOT EXISTS script_versions_user ON script_versions (user_id);

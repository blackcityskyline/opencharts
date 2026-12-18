-- Scope scripts by (user_id, id): 73.1 lets two users import the same legacy
-- `oc_scripts` id, so a globally unique script id collides. Rebuild both
-- tables and keep every existing row; the migration is incremental because a
-- database may already have applied 0047.
CREATE TABLE scripts_new (
    id TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id),
    name TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'indicator',
    applied_version INTEGER,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, id)
);

INSERT INTO scripts_new (id, user_id, name, kind, applied_version, created_at)
SELECT id, user_id, name, kind, applied_version, created_at FROM scripts;

CREATE TABLE script_versions_new (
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
    FOREIGN KEY (user_id, script_id) REFERENCES scripts_new(user_id, id) ON DELETE CASCADE,
    UNIQUE (user_id, script_id, number)
);

INSERT INTO script_versions_new
    (id, user_id, script_id, number, source, message, author, parent, sha256, label, created_at)
SELECT id, user_id, script_id, number, source, message, author, parent, sha256, label, created_at
FROM script_versions;

DROP TABLE script_versions;
DROP TABLE scripts;
ALTER TABLE scripts_new RENAME TO scripts;
ALTER TABLE script_versions_new RENAME TO script_versions;

CREATE INDEX IF NOT EXISTS scripts_user ON scripts (user_id, created_at);
CREATE INDEX IF NOT EXISTS script_versions_script ON script_versions (user_id, script_id, number DESC);
CREATE INDEX IF NOT EXISTS script_versions_user ON script_versions (user_id);

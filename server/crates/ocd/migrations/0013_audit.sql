-- Append-only audit log (docs/ROADMAP.md → 39.4). Nothing updates or deletes a
-- row: the source scan in tests/audit.rs fails if such a statement appears.
CREATE TABLE IF NOT EXISTS audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    account_id TEXT,
    detail_json TEXT NOT NULL DEFAULT '{}',
    result TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS audit_ts ON audit (ts DESC, id DESC);

-- 73.6: an agent's request to apply a script version is a draft the owner
-- confirms. The token writes the request and never changes scripts.applied_version.
CREATE TABLE IF NOT EXISTS script_apply_requests (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id),
    script_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    requested_by TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending',
    created_at INTEGER NOT NULL,
    resolved_at INTEGER,
    FOREIGN KEY (user_id, script_id) REFERENCES scripts(user_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS script_apply_requests_user
    ON script_apply_requests (user_id, state, created_at);

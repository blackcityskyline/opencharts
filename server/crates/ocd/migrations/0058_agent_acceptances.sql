-- 64.3: accepted answers for agent money calls, one day per idempotency key.
-- Keys are scoped by user and token, so two agents cannot collide even when
-- they choose the same key. The fingerprint refuses a different request under
-- the same key; the outcome itself travels on the trade stream.
CREATE TABLE IF NOT EXISTS agent_acceptances (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_id TEXT NOT NULL REFERENCES api_tokens(id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    request_fingerprint TEXT NOT NULL,
    response_json TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, token_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS agent_acceptances_expiry
    ON agent_acceptances (expires_at);

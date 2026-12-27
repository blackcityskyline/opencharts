-- 73.15 (1): the lab spine. A link joins any two owned objects (run, account,
-- trade, session) for one user; the unique key makes a repeated engine write
-- idempotent. Trade and account deletion clears both directions.
CREATE TABLE links (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    from_kind TEXT NOT NULL CHECK (from_kind IN ('run', 'account', 'trade', 'session')),
    from_id TEXT NOT NULL,
    to_kind TEXT NOT NULL CHECK (to_kind IN ('run', 'account', 'trade', 'session')),
    to_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX links_unique
    ON links (user_id, from_kind, from_id, to_kind, to_id, kind);
CREATE INDEX links_from
    ON links (user_id, from_kind, from_id, kind, created_at);
CREATE INDEX links_to
    ON links (user_id, to_kind, to_id, kind, created_at);

CREATE TRIGGER links_trade_delete
AFTER DELETE ON trades
BEGIN
    DELETE FROM links
    WHERE (from_kind = 'trade' AND from_id = OLD.id)
       OR (to_kind = 'trade' AND to_id = OLD.id);
END;

CREATE TRIGGER links_account_delete
AFTER DELETE ON accounts
BEGIN
    DELETE FROM links
    WHERE (from_kind = 'account' AND from_id = OLD.id)
       OR (to_kind = 'account' AND to_id = OLD.id);
END;

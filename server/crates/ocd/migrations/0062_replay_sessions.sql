-- 78.2 — replay paper trades are recorded in the lab ledger with replay time
-- and linked to their replay session through the links spine. Existing trades
-- are untouched: the session association lives in its own additive table.
CREATE TABLE IF NOT EXISTS replay_sessions (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    symbol TEXT NOT NULL,
    session_date TEXT NOT NULL,
    cursor_ts INTEGER,
    last_price REAL,
    status TEXT NOT NULL DEFAULT 'active',
    broker_before TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS replay_sessions_account
    ON replay_sessions (account_id, created_at);
CREATE INDEX IF NOT EXISTS replay_sessions_user
    ON replay_sessions (user_id, account_id, created_at);

CREATE TABLE IF NOT EXISTS replay_session_trades (
    session_id TEXT NOT NULL REFERENCES replay_sessions (id) ON DELETE CASCADE,
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    PRIMARY KEY (session_id, trade_id)
);

CREATE INDEX IF NOT EXISTS replay_session_trades_trade
    ON replay_session_trades (trade_id);

-- Agent trading (docs/ROADMAP.md → 51.6). One mode per agent and account, off
-- by default, with the caps that apply on top of any mode. A draft is what a
-- `propose`/`confirm` agent creates; it is a row, so it survives a restart and
-- expires on its own `expires_at`.
CREATE TABLE IF NOT EXISTS agent_modes (
    token_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('none', 'propose', 'confirm', 'auto')),
    -- Null means "no cap of this kind"; an empty `symbols` means any symbol.
    max_lots_per_order REAL,
    max_open_lots REAL,
    symbols TEXT NOT NULL DEFAULT '[]',
    max_loss_per_day REAL,
    max_orders_per_hour INTEGER,
    -- 51.6: the admission counter for the hourly cap, a conditional UPDATE
    -- like 51.5's quota, so two parallel calls cannot both take the last slot.
    orders_hour_start INTEGER,
    orders_hour_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (token_id, account_id)
);

CREATE TABLE IF NOT EXISTS order_drafts (
    id TEXT PRIMARY KEY,
    token_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    symbol TEXT NOT NULL,
    side TEXT NOT NULL,
    kind TEXT NOT NULL,
    lots REAL NOT NULL,
    price REAL,
    stop REAL,
    take REAL,
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    -- open | executed | cancelled | expired | failed
    state TEXT NOT NULL DEFAULT 'open',
    result_json TEXT
);

CREATE INDEX IF NOT EXISTS order_drafts_open
    ON order_drafts (token_id, account_id, state, expires_at DESC);

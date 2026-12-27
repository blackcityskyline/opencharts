-- 73.15 (2): a journal source value `paper` for a Lab (paper) fill. SQLite
-- cannot alter a CHECK constraint in place, so the trades table is rebuilt
-- with every column and its indexes kept.
CREATE TABLE trades_new (
    id TEXT PRIMARY KEY,
    account_id TEXT,
    external_ref TEXT,
    symbol TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('buy', 'sell')),
    opened_at INTEGER NOT NULL,
    closed_at INTEGER,
    status TEXT NOT NULL CHECK (status IN ('open', 'closed')),
    tick_size TEXT NOT NULL,
    lots_total REAL NOT NULL,
    entry_avg INTEGER NOT NULL,
    exit_avg INTEGER,
    initial_stop INTEGER,
    initial_take INTEGER,
    risk_amount REAL,
    gross REAL NOT NULL DEFAULT 0,
    commission REAL NOT NULL DEFAULT 0,
    swap REAL NOT NULL DEFAULT 0,
    net REAL NOT NULL DEFAULT 0,
    r_multiple REAL,
    mae INTEGER,
    mfe INTEGER,
    session TEXT,
    weekday INTEGER,
    setup TEXT,
    rating INTEGER,
    starred INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL CHECK (source IN ('broker', 'manual', 'import', 'backtest', 'paper')),
    plan_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    pending_context INTEGER NOT NULL DEFAULT 0,
    view_state TEXT,
    close_time_unknown INTEGER NOT NULL DEFAULT 0,
    run_id TEXT,
    user_id INTEGER REFERENCES users(id),
    costs_unknown INTEGER NOT NULL DEFAULT 0,
    entry_time_unknown INTEGER NOT NULL DEFAULT 0
);

INSERT INTO trades_new (
    id, account_id, external_ref, symbol, side, opened_at, closed_at, status,
    tick_size, lots_total, entry_avg, exit_avg, initial_stop, initial_take,
    risk_amount, gross, commission, swap, net, r_multiple, mae, mfe, session,
    weekday, setup, rating, starred, source, plan_id, created_at, updated_at,
    pending_context, view_state, close_time_unknown, run_id, user_id,
    costs_unknown, entry_time_unknown
)
SELECT
    id, account_id, external_ref, symbol, side, opened_at, closed_at, status,
    tick_size, lots_total, entry_avg, exit_avg, initial_stop, initial_take,
    risk_amount, gross, commission, swap, net, r_multiple, mae, mfe, session,
    weekday, setup, rating, starred, source, plan_id, created_at, updated_at,
    pending_context, view_state, close_time_unknown, run_id, user_id,
    costs_unknown, entry_time_unknown
FROM trades;

DROP TABLE trades;
ALTER TABLE trades_new RENAME TO trades;

CREATE UNIQUE INDEX IF NOT EXISTS trades_account_external
    ON trades (account_id, external_ref)
    WHERE external_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS trades_opened_at ON trades (opened_at);
CREATE INDEX IF NOT EXISTS trades_run_id ON trades (run_id) WHERE run_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS trades_user ON trades (user_id, opened_at DESC);

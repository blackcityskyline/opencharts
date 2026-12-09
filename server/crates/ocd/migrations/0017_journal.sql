-- Trade journal (docs/ROADMAP.md → 42.1, docs/JOURNAL.md).
--
-- Prices are integer ticks at `tick_size`, as everywhere in the server; the
-- builder gets the same tick size, tick value and contract size that
-- `/api/symbols` serves, so a deal without a pnl of its own can be valued.
CREATE TABLE IF NOT EXISTS trades (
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
    source TEXT NOT NULL CHECK (source IN ('broker', 'manual', 'import', 'backtest')),
    plan_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- One broker position is one trade; a manual trade has no external ref, so the
-- uniqueness holds only where the reference exists.
CREATE UNIQUE INDEX IF NOT EXISTS trades_account_external
    ON trades (account_id, external_ref)
    WHERE external_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS trades_opened_at ON trades (opened_at);

CREATE TABLE IF NOT EXISTS trade_fills (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('entry', 'add', 'partial', 'exit')),
    side TEXT NOT NULL CHECK (side IN ('buy', 'sell')),
    price INTEGER NOT NULL,
    lots REAL NOT NULL,
    gross REAL NOT NULL DEFAULT 0,
    commission REAL NOT NULL DEFAULT 0,
    swap REAL NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS trade_fills_trade ON trade_fills (trade_id, ts);

CREATE TABLE IF NOT EXISTS tags (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    color TEXT
);

CREATE TABLE IF NOT EXISTS trade_tags (
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    tag_id TEXT NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (trade_id, tag_id)
);

CREATE TABLE IF NOT EXISTS notes (
    id TEXT PRIMARY KEY,
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    ts INTEGER NOT NULL,
    body_md TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS notes_trade ON notes (trade_id, ts);

CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY,
    trade_id TEXT NOT NULL REFERENCES trades (id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('auto', 'upload')),
    path TEXT NOT NULL UNIQUE,
    tf TEXT,
    taken_at INTEGER,
    mime TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    caption TEXT,
    pinned INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS attachments_trade ON attachments (trade_id);

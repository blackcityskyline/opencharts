-- The lab's equity record (docs/ROADMAP.md → 52.2). One row per fill, close,
-- balance operation and per-minute sample, kept for the life of the account.
-- `period` starts at 0 and a reset opens the next one; the old rows stay.
ALTER TABLE accounts ADD COLUMN period INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS lab_equity (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    ts INTEGER NOT NULL,
    period INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('fill', 'close', 'deposit', 'withdrawal', 'reset', 'sample')),
    balance REAL NOT NULL,
    equity REAL NOT NULL
);

CREATE INDEX IF NOT EXISTS lab_equity_account ON lab_equity (account_id, period, ts);

-- A sample is a point of the clock: two ticks in the same second are one
-- sample, and a restart must not duplicate it. Movements (fills, closes,
-- deposits) are kept even when they share a second, so only samples dedupe.
CREATE UNIQUE INDEX IF NOT EXISTS lab_equity_sample
    ON lab_equity (account_id, ts) WHERE kind = 'sample';

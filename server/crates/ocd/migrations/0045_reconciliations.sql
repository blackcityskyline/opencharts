-- 57.2: one row per disagreement between the venue and the ledger. A row
-- stays until the owner chooses; `choice` is what they chose and when.
CREATE TABLE IF NOT EXISTS reconciliations (
    id          TEXT PRIMARY KEY,
    account_id  TEXT NOT NULL,
    -- position_not_in_ledger | ledger_not_at_broker | stuck_order
    kind        TEXT NOT NULL,
    -- the position id, the trade id or the order id this row is about
    subject     TEXT NOT NULL,
    symbol      TEXT NOT NULL DEFAULT '',
    side        TEXT NOT NULL DEFAULT '',
    lots        REAL NOT NULL DEFAULT 0,
    entry       REAL,
    opened_at   INTEGER NOT NULL DEFAULT 0,
    detail      TEXT NOT NULL DEFAULT '',
    seen_at     INTEGER NOT NULL,
    choice      TEXT,
    chosen_at   INTEGER,
    UNIQUE (account_id, kind, subject)
);

CREATE INDEX IF NOT EXISTS reconciliations_open
    ON reconciliations (account_id, choice, kind);

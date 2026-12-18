-- 72.1: durable broker events (rejections, cancellations, disconnects).
-- Fills and closes live in trades/trade_fills; these otherwise vanished on
-- the transient ServerEvent stream.
CREATE TABLE IF NOT EXISTS broker_events (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      TEXT NOT NULL,
    kind            TEXT NOT NULL,
    idempotency_key TEXT NOT NULL DEFAULT '',
    reason          TEXT NOT NULL DEFAULT '',
    ts              INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS broker_events_account
    ON broker_events (account_id, created_at);

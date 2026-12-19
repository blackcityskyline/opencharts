-- 72.2: unresolved broker writes survive an adapter restart.
-- `unknown` rows keep a client order id blocked until reconciliation resolves
-- it; `seen` rows replay the acknowledgment of an order already placed. Keyed
-- by the stored account UUID, not the venue id.
CREATE TABLE IF NOT EXISTS broker_unknown_orders (
    account_id      TEXT NOT NULL,
    client_order_id TEXT NOT NULL,
    state           TEXT NOT NULL,
    intent_json     TEXT NOT NULL,
    ack_json        TEXT,
    created_at      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, client_order_id)
);

CREATE INDEX IF NOT EXISTS broker_unknown_orders_account
    ON broker_unknown_orders (account_id, created_at);

-- Paper broker state, one row per account (docs/ROADMAP.md → 36.1).
-- The whole `PaperBroker` serialises as JSON: orders, positions, the
-- idempotency table. A restart must not duplicate an order.
CREATE TABLE IF NOT EXISTS paper_broker (
    id TEXT PRIMARY KEY,
    state TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- Automatic trade screenshots (docs/ROADMAP.md → 42.9).
--
-- One capture request per (symbol, timeframe, event time), shared by every
-- account whose trade maps to it; `trade_captures` is the per-trade row set.
CREATE TABLE IF NOT EXISTS capture_requests (
    id TEXT PRIMARY KEY,
    symbol TEXT NOT NULL,
    tf TEXT NOT NULL,
    event TEXT NOT NULL,
    event_at INTEGER NOT NULL,
    view_state TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    reason TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    attachment_id TEXT,
    created_at INTEGER NOT NULL,
    served_at INTEGER,
    UNIQUE (symbol, tf, event_at)
);

CREATE TABLE IF NOT EXISTS trade_captures (
    trade_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    PRIMARY KEY (trade_id, request_id)
);

ALTER TABLE attachments ADD COLUMN capture_id TEXT;
ALTER TABLE attachments ADD COLUMN fidelity TEXT NOT NULL DEFAULT 'full';
CREATE UNIQUE INDEX IF NOT EXISTS attachments_capture ON attachments (capture_id)
    WHERE capture_id IS NOT NULL;

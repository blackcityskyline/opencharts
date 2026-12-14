-- The paper lab (docs/ROADMAP.md → 52.1). 44.2 already stores the starting
-- balance, currency and accounting mode inside the `paper_broker` JSON, so a
-- lab account adds only what a paper account never had: what it is for, what a
-- fill costs, what it may do, and where it is in its life.
--
-- Every new column has a default, so an account written by 44.2 reads as an
-- active human account with no costs and no limits.
ALTER TABLE accounts ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN goal TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN hypothesis TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN leverage REAL NOT NULL DEFAULT 0;
ALTER TABLE accounts ADD COLUMN cost_model TEXT NOT NULL DEFAULT '{}';
ALTER TABLE accounts ADD COLUMN limits TEXT NOT NULL DEFAULT '{}';
ALTER TABLE accounts ADD COLUMN kind TEXT NOT NULL DEFAULT 'human';
ALTER TABLE accounts ADD COLUMN status TEXT NOT NULL DEFAULT 'active';
ALTER TABLE accounts ADD COLUMN status_reason TEXT NOT NULL DEFAULT '';
ALTER TABLE accounts ADD COLUMN finished_at INTEGER;

-- Why an account changed state; the reason a pause wrote lives here, newer
-- rows win, and 52.5's report reads the same table.
CREATE TABLE IF NOT EXISTS lab_journal (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id TEXT NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    body TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS lab_journal_account ON lab_journal (account_id, ts);

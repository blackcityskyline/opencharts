-- Trade manager runtime (docs/ROADMAP.md → 44.3). One row per managed trade:
-- the plan the owner chose and the manager's state, both JSON. The action
-- counter lives in the state, so a restart resumes without repeating a close.
CREATE TABLE IF NOT EXISTS trade_manager (
    trade_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    plan TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

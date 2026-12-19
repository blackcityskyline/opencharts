-- 70.24: the kill switch was one box-wide flag on `trading_state` id 1, so
-- one user stopping their trading stopped everyone's (ROADMAP 70.24 (3)).
-- Each user now carries their own switch, keyed by user_id. The legacy
-- `trading_state` row stays only for the one-time carry; `users::ensure_owner`
-- moves a raised switch to the existing users once (a static migration runs
-- before that function creates the first owner) and clears the old flag.
CREATE TABLE IF NOT EXISTS trading_kill_switches (
    user_id INTEGER PRIMARY KEY REFERENCES users(id),
    kill_switch INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

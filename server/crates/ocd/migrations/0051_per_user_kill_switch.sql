-- 70.24: the kill switch was one box-wide flag on `trading_state` id 1, so
-- one user stopping their trading stopped everyone's (ROADMAP 70.24 (3)).
-- Each user now carries their own switch, keyed by user_id. The legacy
-- `trading_state` row stays only for the one-time PIN move; a switch that
-- was already raised carries to every existing user once. New users start
-- unkilled and rows are written lazily by kill/unlock.
CREATE TABLE IF NOT EXISTS trading_kill_switches (
    user_id INTEGER PRIMARY KEY REFERENCES users(id),
    kill_switch INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

INSERT OR IGNORE INTO trading_kill_switches (user_id, kill_switch, updated_at)
SELECT id, COALESCE((SELECT kill_switch FROM trading_state WHERE id = 1), 0), 0
FROM users;

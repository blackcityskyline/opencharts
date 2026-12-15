-- The trading PIN was a box-wide singleton, `trading_state` id 1 (ROADMAP
-- 69.11): money commands belong to a user (docs/design/ACCOUNTS.md), so the
-- hash moves to the user's row and a second user starts with none. The copy
-- itself cannot live here: a static migration runs before `users::ensure_owner`
-- assigns the old row's `user_id`, so `ensure_owner` moves the hash once,
-- idempotently, and clears the singleton.
CREATE TABLE IF NOT EXISTS trading_pins (
    user_id INTEGER PRIMARY KEY REFERENCES users (id),
    pin_hash TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

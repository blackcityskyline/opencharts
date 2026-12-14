-- Accounts (docs/design/ACCOUNTS.md, ROADMAP 69.1): one owner today, the
-- schema ready for many. Every owned row carries `user_id`; the owner row is
-- made from `OCD_OWNER` at startup (`users::ensure_owner`) and existing rows
-- are assigned to him there, because a static migration cannot know the
-- configured name. Market-data tables (candles, archive, calendar, spreads)
-- and the `meta` markers stay user-less: they are the feed's, not a user's.
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    disabled INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE sessions ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE kv ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE alert_events ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE alert_fired ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE push_subscriptions ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE paper_broker ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE secrets ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE accounts ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trading_state ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE unlock_tokens ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE audit ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE api_tokens ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trades ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trade_fills ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE tags ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trade_tags ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE notes ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE attachments ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE capture_requests ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trade_captures ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE import_presets ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE import_rows ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE trade_manager ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE sources ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE lab_journal ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE lab_equity ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE named_metrics ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE saved_queries ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE agent_modes ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE order_drafts ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE proxies ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE cost_profiles ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE cost_rules ADD COLUMN user_id INTEGER REFERENCES users(id);

CREATE INDEX IF NOT EXISTS kv_user_key ON kv (user_id, key);
CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user_id);
CREATE INDEX IF NOT EXISTS alert_events_user ON alert_events (user_id, ts DESC);
CREATE INDEX IF NOT EXISTS push_subscriptions_user ON push_subscriptions (user_id);
CREATE INDEX IF NOT EXISTS secrets_user ON secrets (user_id);
CREATE INDEX IF NOT EXISTS accounts_user ON accounts (user_id);
CREATE INDEX IF NOT EXISTS unlock_tokens_user ON unlock_tokens (user_id);
CREATE INDEX IF NOT EXISTS audit_user ON audit (user_id, ts DESC);
CREATE INDEX IF NOT EXISTS api_tokens_user ON api_tokens (user_id);
CREATE INDEX IF NOT EXISTS trades_user ON trades (user_id, opened_at DESC);
CREATE INDEX IF NOT EXISTS trade_fills_user ON trade_fills (user_id, trade_id, ts);
CREATE INDEX IF NOT EXISTS notes_user ON notes (user_id, trade_id, ts);
CREATE INDEX IF NOT EXISTS attachments_user ON attachments (user_id, trade_id);
CREATE INDEX IF NOT EXISTS sources_user ON sources (user_id, kind);
CREATE INDEX IF NOT EXISTS lab_journal_user ON lab_journal (user_id, account_id, ts);
CREATE INDEX IF NOT EXISTS lab_equity_user ON lab_equity (user_id, account_id, period, ts);
CREATE INDEX IF NOT EXISTS order_drafts_user ON order_drafts (user_id, token_id, account_id);
CREATE INDEX IF NOT EXISTS proxies_user ON proxies (user_id, owner, name);
CREATE INDEX IF NOT EXISTS cost_profiles_user ON cost_profiles (user_id, owner, name);

-- Agent identity (docs/ROADMAP.md → 51.5). Every API token is an agent: a
-- kind, the accounts it may see, a per-minute rate limit, a daily call quota
-- and the counters the quota is enforced from. An empty `allowed_accounts`
-- means every configured account; the agent's own lab accounts are always
-- visible to it (52.6).
ALTER TABLE api_tokens ADD COLUMN kind TEXT NOT NULL DEFAULT 'assistant';
ALTER TABLE api_tokens ADD COLUMN allowed_accounts TEXT NOT NULL DEFAULT '[]';
ALTER TABLE api_tokens ADD COLUMN rate_limit_per_minute INTEGER NOT NULL DEFAULT 0;
ALTER TABLE api_tokens ADD COLUMN daily_quota INTEGER NOT NULL DEFAULT 0;
ALTER TABLE api_tokens ADD COLUMN calls_day TEXT;
ALTER TABLE api_tokens ADD COLUMN calls_today INTEGER NOT NULL DEFAULT 0;
-- The per-minute window is a counter too, not a count of audit rows: two
-- parallel calls must not both see "one slot left".
ALTER TABLE api_tokens ADD COLUMN minute_start INTEGER NOT NULL DEFAULT 0;
ALTER TABLE api_tokens ADD COLUMN calls_minute INTEGER NOT NULL DEFAULT 0;

-- The rate limit counts the agent's own audit rows in the last minute.
CREATE INDEX IF NOT EXISTS audit_actor_ts ON audit (actor, ts DESC);

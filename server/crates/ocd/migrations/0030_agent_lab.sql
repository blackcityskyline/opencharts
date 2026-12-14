-- 52.6: a lab account knows which MCP token (agent) created it, and a token
-- carries the cap on how many active lab accounts it may hold.
ALTER TABLE accounts ADD COLUMN lab_owner TEXT;
ALTER TABLE api_tokens ADD COLUMN max_lab_accounts INTEGER NOT NULL DEFAULT 5;

CREATE INDEX IF NOT EXISTS accounts_lab_owner ON accounts (lab_owner);

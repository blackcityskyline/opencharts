-- 51.9: the owner may let one agent run money commands through the terminal
-- tab. Off by default, per account; enabling it for a live account needs the
-- typed account name and the PIN (never an MCP call).
ALTER TABLE agent_modes ADD COLUMN ui_money INTEGER NOT NULL DEFAULT 0;

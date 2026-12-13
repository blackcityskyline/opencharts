-- 66.4: a source may ask to leave the proxy directly when the proxy fails.
-- Off by default; the header of `net.rs` and docs/PROXY.md explain why.
ALTER TABLE sources ADD COLUMN fallback_direct INTEGER NOT NULL DEFAULT 0;
-- The class of the last proxy failure (`connect`, `auth`, ...), so the Sources
-- page can say more than "proxy_error" without a second status column.
ALTER TABLE sources ADD COLUMN status_detail TEXT NOT NULL DEFAULT '';
-- Accounts follow the same rule; 66.5 gates the switch on a trading account.
ALTER TABLE accounts ADD COLUMN fallback_direct INTEGER NOT NULL DEFAULT 0;
-- The last owner-run test of this profile, so the Sources page can show it
-- next to the source that uses the route (66.4). `last_test_error` empty with
-- a non-zero timestamp is a passing test.
ALTER TABLE proxies ADD COLUMN last_test_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE proxies ADD COLUMN last_test_error TEXT NOT NULL DEFAULT '';

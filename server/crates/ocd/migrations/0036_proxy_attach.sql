-- 66.2: which proxy a source or an account leaves through.
--
-- NULL takes the global default (`oc_proxy` in kv); 'direct' means no proxy
-- whatever the default says; anything else is a proxies.id. No foreign key:
-- a profile is validated where it is written and a stale id fails the route
-- instead of silently going direct.
ALTER TABLE sources ADD COLUMN proxy_id TEXT;
ALTER TABLE accounts ADD COLUMN proxy_id TEXT;

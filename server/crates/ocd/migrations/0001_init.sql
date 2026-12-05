-- The runner has to work before there is a schema to migrate. Real tables land
-- with the steps that use them (sessions, kv, alert events).
PRAGMA user_version = 1;

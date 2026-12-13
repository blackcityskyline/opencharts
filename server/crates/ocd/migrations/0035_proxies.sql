-- Outbound proxy profiles (docs/ROADMAP.md → 66.1).
--
-- One row per proxy the owner may attach to a source or an account. The
-- password is a pointer into `secrets` (39.1), never a column here; `kind` is
-- `http` (CONNECT), `socks5` or `socks5h` (the name is resolved by the proxy,
-- so no DNS leak). A name is unique for one owner, the same rule `sources`
-- uses for its labels.
CREATE TABLE IF NOT EXISTS proxies (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    password_ref TEXT,
    created_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS proxies_owner_name ON proxies (owner, name);

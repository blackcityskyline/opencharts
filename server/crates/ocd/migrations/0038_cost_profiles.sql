-- Cost profiles (docs/ROADMAP.md → 56.2). A profile is a named set of costs,
-- per symbol or per class of symbols, by market condition. The built-in
-- default profile is not a row (src/costs.rs), so deleting the last profile
-- cannot leave a report with no numbers.
CREATE TABLE IF NOT EXISTS cost_profiles (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    name TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS cost_profiles_name ON cost_profiles (owner, name);

-- `target` is a terminal symbol id (`EURUSD`) or `class:fx_major`. A symbol
-- rule beats a class rule for the same condition.
CREATE TABLE IF NOT EXISTS cost_rules (
    profile_id TEXT NOT NULL REFERENCES cost_profiles (id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    condition TEXT NOT NULL,
    spread_pips REAL NOT NULL DEFAULT 0,
    commission_per_lot REAL NOT NULL DEFAULT 0,
    swap INTEGER NOT NULL DEFAULT 1,
    slippage_pips REAL NOT NULL DEFAULT 0,
    PRIMARY KEY (profile_id, target, condition)
);

-- The spread a venue showed, one row per symbol per minute, in pips. `proxy`
-- marks a pure feed broker's spread: it is a labelled stand-in for the
-- owner's own, never a silent substitute.
CREATE TABLE IF NOT EXISTS spread_m1 (
    symbol TEXT NOT NULL,
    ts INTEGER NOT NULL,
    source TEXT NOT NULL,
    min REAL NOT NULL,
    avg REAL NOT NULL,
    max REAL NOT NULL,
    proxy INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (symbol, ts)
);

CREATE INDEX IF NOT EXISTS spread_m1_ts ON spread_m1 (ts);

-- The profile a lab or backtest account trades on (56.2); empty means the
-- account's own `cost_model`, which 52.3 already reads.
ALTER TABLE accounts ADD COLUMN cost_profile TEXT NOT NULL DEFAULT '';

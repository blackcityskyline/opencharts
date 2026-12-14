-- Self-describing statistics (docs/ROADMAP.md → 51.4). A named metric is a
-- measure over the existing primitives (metric + unit + aggregates), not code:
-- the same parsers that validate a query validate this row. A saved query is a
-- whole `stats_query` body, validated before it is stored.
CREATE TABLE IF NOT EXISTS named_metrics (
    name TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    metric TEXT NOT NULL,
    unit TEXT NOT NULL,
    aggregates TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS saved_queries (
    name TEXT PRIMARY KEY,
    description TEXT NOT NULL,
    query TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

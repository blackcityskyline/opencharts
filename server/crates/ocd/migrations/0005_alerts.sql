CREATE TABLE IF NOT EXISTS alert_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    drawing_id TEXT NOT NULL,
    symbol TEXT NOT NULL,
    kind TEXT NOT NULL,
    price REAL NOT NULL,
    ts INTEGER NOT NULL,
    message TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS alert_events_ts ON alert_events (ts DESC);

CREATE TABLE IF NOT EXISTS alert_fired (
    drawing_id TEXT PRIMARY KEY,
    fired_at INTEGER NOT NULL
);

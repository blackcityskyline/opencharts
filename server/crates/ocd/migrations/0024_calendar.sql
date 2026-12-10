-- Economic calendar (docs/ROADMAP.md → 46.1, 46.3).
-- Times are UTC seconds; `ts_kind` keeps the site's own word for events that
-- are not a clock time. `calendar_months` is the backfill's resume list.
CREATE TABLE IF NOT EXISTS calendar_events (
    id TEXT PRIMARY KEY,
    ts INTEGER NOT NULL,
    ts_kind TEXT NOT NULL DEFAULT 'time'
        CHECK (ts_kind IN ('time', 'tentative', 'all_day')),
    currency TEXT NOT NULL,
    title TEXT NOT NULL,
    impact TEXT NOT NULL CHECK (impact IN ('low', 'medium', 'high', 'holiday')),
    forecast TEXT NOT NULL DEFAULT '',
    previous TEXT NOT NULL DEFAULT '',
    actual TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS calendar_events_ts ON calendar_events (ts);

CREATE TABLE IF NOT EXISTS calendar_months (
    month TEXT PRIMARY KEY,
    done_at INTEGER NOT NULL,
    rows INTEGER NOT NULL DEFAULT 0
);

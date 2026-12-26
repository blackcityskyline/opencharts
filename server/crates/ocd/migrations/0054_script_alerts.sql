-- 73.13: a script armed on the server runs only at bar close and only from
-- the owner-applied version. The arm columns live on the script row; the
-- fired table gives one alert per script, alert key and closed bar across
-- restarts and disarms. Script alert rows in alert_events carry the script
-- id, applied version and closed-bar time.
ALTER TABLE scripts ADD COLUMN armed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scripts ADD COLUMN arm_symbol TEXT;
ALTER TABLE scripts ADD COLUMN arm_interval TEXT;
ALTER TABLE scripts ADD COLUMN arm_inputs TEXT NOT NULL DEFAULT '{}';
ALTER TABLE scripts ADD COLUMN arm_last_bar_time INTEGER;
ALTER TABLE scripts ADD COLUMN arm_last_run_at INTEGER;
ALTER TABLE scripts ADD COLUMN arm_last_duration_ms INTEGER;
ALTER TABLE scripts ADD COLUMN arm_last_error TEXT;
ALTER TABLE scripts ADD COLUMN arm_limit_failures INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS script_alert_fired (
    user_id INTEGER NOT NULL REFERENCES users(id),
    script_id TEXT NOT NULL,
    alert_key TEXT NOT NULL,
    bar_time INTEGER NOT NULL,
    fired_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, script_id, alert_key, bar_time),
    FOREIGN KEY (user_id, script_id) REFERENCES scripts(user_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS script_alert_fired_user
    ON script_alert_fired (user_id, script_id);

ALTER TABLE alert_events ADD COLUMN script_id TEXT;
ALTER TABLE alert_events ADD COLUMN script_version INTEGER;
ALTER TABLE alert_events ADD COLUMN bar_time INTEGER;

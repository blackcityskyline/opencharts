//! Server-side script alerts at bar close (docs/ROADMAP.md → 73.13).
//!
//! The owner-applied version of an armed script is the only thing that runs.
//! A single serialized scheduler checks the chart symbol/interval's last closed
//! bar from the archive and runs the existing QuickJS host with its memory
//! limit and a 500 ms interrupt deadline. Alerts go through the existing
//! `alert_events`, `ServerEvent::Alert` and notifier paths.

use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::{
    archive::{Archive, Candle, Timeframe},
    notifier::{self, Notification, Notifier},
    scripts::{self, ArmedScriptRow},
    AppState, ServerEvent,
};

const HISTORY_BARS: i64 = 500;
const OUTER_GRACE: Duration = Duration::from_secs(2);
const DISARM_AFTER: i64 = 3;

fn run_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

/// One server script-alert scheduler, driven by ticks/time checks (never price
/// ticks themselves): a run happens only for a closed chart interval.
pub struct Engine {
    state: AppState,
    notifiers: Vec<Arc<dyn Notifier>>,
}

impl Engine {
    pub fn new(state: AppState, notifiers: Vec<Arc<dyn Notifier>>) -> Self {
        Self { state, notifiers }
    }

    /// Check every armed script against `now`: run only scripts whose last
    /// closed chart bar has not been attempted yet. Serialized process-wide so
    /// only one script runs at a time on the server.
    pub async fn process_due(&self, now: i64) -> Result<usize, sqlx::Error> {
        let _gate = run_gate().lock().await;
        let rows: Vec<ArmedScriptRow> = sqlx::query_as(
            "SELECT user_id, id, name, applied_version, armed, arm_symbol, arm_interval, \
             arm_inputs, arm_last_bar_time, arm_last_run_at, arm_last_duration_ms, \
             arm_last_error, arm_limit_failures FROM scripts WHERE armed = 1 \
             ORDER BY user_id, id",
        )
        .fetch_all(&self.state.pool)
        .await?;
        let mut runs = 0;
        let mut disarmed_users: HashSet<i64> = HashSet::new();
        for row in rows {
            if disarmed_users.contains(&row.user_id) {
                continue;
            }
            if kill_switch(&self.state.pool, row.user_id).await? {
                scripts::disarm_user(&self.state, row.user_id).await?;
                disarmed_users.insert(row.user_id);
                continue;
            }
            let Some((symbol, interval, inputs)) = arm_config(&row) else {
                disarm(&self.state.pool, &row, "invalid server arm configuration").await?;
                continue;
            };
            let Some((runtime_tf, archive_tf)) = oc_core::scripts::normalize_interval(&interval)
            else {
                disarm(&self.state.pool, &row, "unknown armed interval").await?;
                continue;
            };
            let Some(timeframe) = Timeframe::parse(archive_tf) else {
                disarm(&self.state.pool, &row, "unknown armed interval").await?;
                continue;
            };
            let seconds = timeframe.seconds().max(1);
            let closed = now.div_euclid(seconds) * seconds - seconds;
            if closed <= row.arm_last_bar_time.unwrap_or(i64::MIN) {
                continue;
            }
            let Some(applied) =
                scripts::server_applied_version(&self.state.pool, row.user_id, &row.id).await?
            else {
                disarm(
                    &self.state.pool,
                    &row,
                    "the applied version is no longer owner-authored",
                )
                .await?;
                continue;
            };
            let (source, archive_symbol) = crate::archive::split_id(&symbol);
            let to = closed + seconds;
            let from = to - HISTORY_BARS * seconds;
            let bars = Archive::new(self.state.reader().clone())
                .read(source, archive_symbol, from, to, timeframe)
                .await?;
            if bars.last().map(|bar| bar.time) != Some(closed) {
                // No complete closed bar for this bucket yet (market closed,
                // archive backfill in flight). Leave the pointer alone so it is
                // picked up if/when data arrives.
                continue;
            }
            runs += 1;
            self.run_one(
                &row,
                &symbol,
                runtime_tf,
                &applied.source,
                applied.number,
                &inputs,
                &bars,
                closed,
                now,
            )
            .await?;
        }
        Ok(runs)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_one(
        &self,
        row: &ArmedScriptRow,
        symbol: &str,
        runtime_tf: &str,
        source: &str,
        version: i64,
        inputs: &Value,
        bars: &[Candle],
        closed: i64,
        now: i64,
    ) -> Result<(), sqlx::Error> {
        let (archive_source, archive_symbol) = crate::archive::split_id(symbol);
        let tick_size = Archive::new(self.state.reader().clone())
            .tick_size(archive_source, archive_symbol)
            .await
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0);
        let options = json!({
            "symbol": symbol,
            "timeframe": runtime_tf,
            "tickSize": tick_size,
            "inputs": inputs.as_object().cloned().unwrap_or_default(),
            "live": true,
            "barClose": true,
        });
        let candles_json = serde_json::to_string(bars).unwrap_or_else(|_| "[]".to_owned());
        let options_json = options.to_string();
        let source = source.to_owned();
        let started = Instant::now();
        let raw = match tokio::time::timeout(
            OUTER_GRACE,
            tokio::task::spawn_blocking(move || {
                scripts::evaluate_server_bar(source, candles_json, options_json)
            }),
        )
        .await
        {
            Ok(Ok(Ok(raw))) => Ok(raw),
            Ok(Ok(Err(error))) => Err(error),
            Ok(Err(error)) => Err(format!("script host failed: {error}")),
            Err(_) => Err("script exceeded its time budget".to_owned()),
        };
        let duration_ms = started.elapsed().as_millis() as i64;

        let mut error_message: Option<String> = None;
        let mut is_limit = false;
        let mut alerts: Vec<Value> = Vec::new();
        let mut ok = false;
        match raw {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(host) => {
                    let result = host.get("result").cloned().unwrap_or(Value::Null);
                    let error = result
                        .get("error")
                        .cloned()
                        .filter(|value| !value.is_null())
                        .or_else(|| host.get("error").cloned().filter(|value| !value.is_null()));
                    ok = error.is_none()
                        && result.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    if !ok {
                        let kind = error
                            .as_ref()
                            .and_then(|value| value.get("kind"))
                            .and_then(Value::as_str)
                            .unwrap_or("runtime");
                        let message = error
                            .as_ref()
                            .and_then(|value| value.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or("script failed")
                            .to_owned();
                        let lower = message.to_ascii_lowercase();
                        is_limit = kind == "limit"
                            || lower.contains("out of memory")
                            || lower.contains("memory limit")
                            || lower.contains("interrupted");
                        error_message = Some(message);
                    } else {
                        alerts = result
                            .get("alerts")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                    }
                }
                Err(error) => {
                    error_message = Some(format!("script host returned invalid json: {error}"));
                }
            },
            Err(error) => {
                is_limit = error.contains("time budget") || error.contains("budget");
                error_message = Some(error);
            }
        }

        let failures = if is_limit {
            row.arm_limit_failures + 1
        } else {
            0
        };
        let disarm_now = is_limit && failures >= DISARM_AFTER;
        if disarm_now {
            sqlx::query(
                "UPDATE scripts SET armed = 0, arm_last_bar_time = ?, arm_last_run_at = ?, \
                 arm_last_duration_ms = ?, arm_last_error = ?, arm_limit_failures = ? \
                 WHERE user_id = ? AND id = ?",
            )
            .bind(closed)
            .bind(now)
            .bind(duration_ms)
            .bind(error_message.as_deref())
            .bind(failures)
            .bind(row.user_id)
            .bind(&row.id)
            .execute(&self.state.pool)
            .await?;
            self.tell_owner_disarmed(
                row,
                symbol,
                error_message.as_deref().unwrap_or("limit"),
                now,
                bars.last().map(|bar| bar.close).unwrap_or(0.0),
            )
            .await;
        } else {
            sqlx::query(
                "UPDATE scripts SET arm_last_bar_time = ?, arm_last_run_at = ?, \
                 arm_last_duration_ms = ?, arm_last_error = ?, arm_limit_failures = ? \
                 WHERE user_id = ? AND id = ?",
            )
            .bind(closed)
            .bind(now)
            .bind(duration_ms)
            .bind(error_message.as_deref())
            .bind(failures)
            .bind(row.user_id)
            .bind(&row.id)
            .execute(&self.state.pool)
            .await?;
        }
        if ok && !alerts.is_empty() {
            if let Some(bar) = bars.last() {
                self.fire(symbol, row, version, bar, closed, alerts).await?;
            }
        }
        Ok(())
    }

    async fn fire(
        &self,
        symbol: &str,
        row: &ArmedScriptRow,
        version: i64,
        bar: &Candle,
        bar_time: i64,
        alerts: Vec<Value>,
    ) -> Result<(), sqlx::Error> {
        for alert in alerts {
            let key = alert
                .get("key")
                .and_then(Value::as_str)
                .filter(|key| !key.is_empty())
                .unwrap_or("alert");
            let message = alert
                .get("message")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .unwrap_or(key);
            let inserted = sqlx::query(
                "INSERT OR IGNORE INTO script_alert_fired \
                 (user_id, script_id, alert_key, bar_time, fired_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(row.user_id)
            .bind(&row.id)
            .bind(key)
            .bind(bar_time)
            .bind(crate::now_seconds())
            .execute(&self.state.pool)
            .await?;
            if inserted.rows_affected() == 0 {
                continue;
            }
            let drawing_id = format!("script:{}:{key}", row.id);
            let stored = sqlx::query(
                "INSERT INTO alert_events \
                 (drawing_id, symbol, kind, price, ts, message, user_id, script_id, script_version, bar_time) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&drawing_id)
            .bind(symbol)
            .bind(key)
            .bind(bar.close)
            .bind(bar_time)
            .bind(message)
            .bind(row.user_id)
            .bind(&row.id)
            .bind(version)
            .bind(bar_time)
            .execute(&self.state.pool)
            .await?;
            let id = stored.last_insert_rowid();
            self.state.announce(ServerEvent::Alert {
                id,
                symbol: symbol.to_owned(),
                kind: key.to_owned(),
                price: bar.close,
                ts: bar_time,
                message: message.to_owned(),
                script_id: Some(row.id.clone()),
                script_version: Some(version),
                bar_time: Some(bar_time),
                user_id: row.user_id,
            });
            let decimals = self.state.interest().decimals(symbol).unwrap_or(5);
            let notification = Notification {
                symbol: symbol.to_owned(),
                kind: key.to_owned(),
                price: bar.close,
                ts: bar_time,
                message: message.to_owned(),
                up: bar.close >= bar.open,
                decimals,
            };
            let notifiers = self.notifiers.clone();
            tokio::spawn(async move {
                notifier::notify_all(&notifiers, &notification).await;
            });
        }
        Ok(())
    }

    async fn tell_owner_disarmed(
        &self,
        row: &ArmedScriptRow,
        symbol: &str,
        error: &str,
        now: i64,
        price: f64,
    ) {
        let message = format!(
            "Script \"{}\" was disarmed on the server after {DISARM_AFTER} limit failures: {error}",
            row.name
        );
        tracing::warn!(script = %row.id, user_id = row.user_id, %error, "server script disarmed");
        let decimals = self.state.interest().decimals(symbol).unwrap_or(5);
        let notification = Notification {
            symbol: symbol.to_owned(),
            kind: "script_disarmed".to_owned(),
            price,
            ts: now,
            message,
            up: true,
            decimals,
        };
        let notifiers = self.notifiers.clone();
        tokio::spawn(async move {
            notifier::notify_all(&notifiers, &notification).await;
        });
    }
}

fn arm_config(row: &ArmedScriptRow) -> Option<(String, String, Value)> {
    let symbol = row.arm_symbol.clone().filter(|value| !value.is_empty())?;
    let interval = row.arm_interval.clone().filter(|value| !value.is_empty())?;
    let inputs: Value = serde_json::from_str(&row.arm_inputs).unwrap_or_else(|_| json!({}));
    if !inputs.is_object() {
        return None;
    }
    Some((symbol, interval, inputs))
}

async fn kill_switch(pool: &SqlitePool, user_id: i64) -> Result<bool, sqlx::Error> {
    let value: Option<i64> =
        sqlx::query_scalar("SELECT kill_switch FROM trading_kill_switches WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(value.unwrap_or(0) != 0)
}

async fn disarm(pool: &SqlitePool, row: &ArmedScriptRow, reason: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE scripts SET armed = 0, arm_last_bar_time = NULL, arm_limit_failures = 0, \
         arm_last_error = ? WHERE user_id = ? AND id = ?",
    )
    .bind(reason)
    .bind(row.user_id)
    .bind(&row.id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Start the single bar-close scheduler. Called once from `main`.
pub fn spawn(state: AppState, notifiers: Vec<Arc<dyn Notifier>>) {
    tokio::spawn(async move {
        let engine = Engine::new(state, notifiers);
        let mut every = tokio::time::interval(Duration::from_millis(250));
        loop {
            every.tick().await;
            if let Err(error) = engine.process_due(crate::now_seconds()).await {
                tracing::warn!(%error, "script alert scheduler failed");
            }
        }
    });
}

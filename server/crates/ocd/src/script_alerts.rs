//! Server-side script alerts at bar close (docs/ROADMAP.md → 73.13).
//!
//! The owner-applied version of an armed script is the only thing that runs.
//! A single serialized scheduler checks the chart symbol/interval's last closed
//! bar from the archive and runs the existing QuickJS host with its memory
//! limit and a 500 ms interrupt deadline. Alerts go through the existing
//! `alert_events`, `ServerEvent::Alert` and notifier paths.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex as StdMutex, OnceLock},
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

/// Cap history by M1 rows so a daily script does not read hundreds of days of
/// raw minute rows on every retry; smaller intervals still get up to 500 bars.
const MAX_HISTORY_ROWS: i64 = 100_000;
const MAX_HISTORY_BARS: i64 = 500;
const DISARM_AFTER: i64 = 3;
const RETRY_MAX_SECONDS: i64 = 30;

fn sched_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

fn run_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

struct Miss {
    closed: i64,
    attempts: u32,
    retry_at: i64,
}

/// One server script-alert scheduler, driven by ticks/time checks (never price
/// ticks themselves): a run happens only for a closed chart interval.
pub struct Engine {
    state: AppState,
    notifiers: Vec<Arc<dyn Notifier>>,
    misses: StdMutex<HashMap<(i64, String), Miss>>,
}

impl Engine {
    pub fn new(state: AppState, notifiers: Vec<Arc<dyn Notifier>>) -> Self {
        Self {
            state,
            notifiers,
            misses: StdMutex::new(HashMap::new()),
        }
    }

    /// Check every armed script against `now`: run only scripts whose last
    /// closed chart bar has not been attempted yet. Scheduler passes are
    /// serialized, and the QuickJS run gate ensures one script runs at a time.
    pub async fn process_due(&self, now: i64) -> Result<usize, sqlx::Error> {
        let _scheduler = sched_gate().lock().await;
        let rows: Vec<ArmedScriptRow> = sqlx::query_as(
            "SELECT user_id, id, name, applied_version, armed, arm_symbol, arm_interval, \
             arm_inputs, arm_last_bar_time, arm_last_run_at, arm_last_duration_ms, \
             arm_last_error, arm_limit_failures FROM scripts WHERE armed = 1 \
             ORDER BY user_id, id",
        )
        .fetch_all(&self.state.pool)
        .await?;
        let live: HashSet<(i64, String)> = rows
            .iter()
            .map(|row| (row.user_id, row.id.clone()))
            .collect();
        self.misses
            .lock()
            .expect("script miss cache")
            .retain(|key, _| live.contains(key));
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
            let key = (row.user_id, row.id.clone());
            let cooling = self
                .misses
                .lock()
                .expect("script miss cache")
                .get(&key)
                .is_some_and(|miss| miss.closed == closed && now < miss.retry_at);
            if cooling {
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
            let per_minute = (seconds / 60).max(1);
            let history_bars = (MAX_HISTORY_ROWS / per_minute).clamp(2, MAX_HISTORY_BARS);
            let from = to - history_bars * seconds;
            let bars = Archive::new(self.state.reader().clone())
                .read(source, archive_symbol, from, to, timeframe)
                .await?;
            if bars.last().map(|bar| bar.time) != Some(closed) {
                // No complete closed bar for this bucket yet (market closed,
                // unknown symbol, archive still catching up). Back off instead
                // of polling a huge range every 250 ms.
                let attempts = self
                    .misses
                    .lock()
                    .expect("script miss cache")
                    .get(&key)
                    .filter(|miss| miss.closed == closed)
                    .map(|miss| miss.attempts.saturating_add(1))
                    .unwrap_or(1);
                let delay = 1_i64
                    .checked_shl(attempts.saturating_sub(1).min(5))
                    .unwrap_or(RETRY_MAX_SECONDS)
                    .min(RETRY_MAX_SECONDS);
                self.misses.lock().expect("script miss cache").insert(
                    key,
                    Miss {
                        closed,
                        attempts,
                        retry_at: now.saturating_add(delay),
                    },
                );
                continue;
            }
            self.misses.lock().expect("script miss cache").remove(&key);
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
        let raw = {
            // One scheduled QuickJS run at a time, and the gate is held until
            // the blocking host call really returns (no detached task).
            let _run = run_gate().lock().await;
            match tokio::task::spawn_blocking(move || {
                scripts::evaluate_server_bar(source, candles_json, options_json)
            })
            .await
            {
                Ok(Ok(raw)) => Ok(raw),
                Ok(Err(error)) => Err(error),
                Err(error) => Err(format!("script host failed: {error}")),
            }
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
                        let deadline_or_memory = lower.contains("time budget")
                            || lower.contains("out of memory")
                            || lower.contains("memory limit")
                            || lower.contains("interrupted");
                        is_limit = deadline_or_memory
                            || (kind == "limit" && !lower.contains("operation budget"));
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
                let lower = error.to_ascii_lowercase();
                is_limit = lower.contains("time budget")
                    || lower.contains("out of memory")
                    || lower.contains("memory limit")
                    || lower.contains("interrupted");
                error_message = Some(error);
            }
        }

        let failures = if is_limit {
            row.arm_limit_failures.saturating_add(1)
        } else if ok {
            0
        } else {
            row.arm_limit_failures
        };
        let disarm_now = is_limit && failures >= DISARM_AFTER;
        if ok && !alerts.is_empty() {
            if let Some(bar) = bars.last() {
                self.fire(symbol, row, version, bar, closed, alerts).await?;
            }
        }
        // Do not re-arm a script the owner disarmed or the kill switch stopped
        // while this run was in flight: a normal update applies only while the
        // row is still armed; the auto-disarm update always lands.
        let updated = sqlx::query(
            "UPDATE scripts SET armed = CASE WHEN ? = 1 THEN 0 ELSE armed END, \
             arm_last_bar_time = ?, arm_last_run_at = ?, arm_last_duration_ms = ?, \
             arm_last_error = ?, arm_limit_failures = ? \
             WHERE user_id = ? AND id = ? AND (armed = 1 OR ? = 1)",
        )
        .bind(i64::from(disarm_now))
        .bind(closed)
        .bind(now)
        .bind(duration_ms)
        .bind(error_message.as_deref())
        .bind(failures)
        .bind(row.user_id)
        .bind(&row.id)
        .bind(i64::from(disarm_now))
        .execute(&self.state.pool)
        .await?;
        if disarm_now && updated.rows_affected() > 0 {
            self.tell_owner_disarmed(
                row,
                symbol,
                version,
                closed,
                now,
                bars.last().map(|bar| bar.close).unwrap_or(0.0),
                error_message.as_deref().unwrap_or("limit"),
            )
            .await?;
        }
        Ok(())
    }

    async fn notifiers_for(&self, user_id: i64) -> Vec<Arc<dyn Notifier>> {
        let owner = crate::users::resolve_owner_id(&self.state.pool).await;
        if owner == Some(user_id) {
            self.notifiers.clone()
        } else {
            self.notifiers
                .iter()
                .filter(|notifier| notifier.per_user())
                .cloned()
                .collect()
        }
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
            let mut tx = self.state.pool.begin().await?;
            let inserted = sqlx::query(
                "INSERT OR IGNORE INTO script_alert_fired \
                 (user_id, script_id, alert_key, bar_time, fired_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(row.user_id)
            .bind(&row.id)
            .bind(key)
            .bind(bar_time)
            .bind(crate::now_seconds())
            .execute(&mut *tx)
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
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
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
            let notifiers = self.notifiers_for(row.user_id).await;
            let user_id = row.user_id;
            tokio::spawn(async move {
                notifier::notify_user(&notifiers, user_id, &notification).await;
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn tell_owner_disarmed(
        &self,
        row: &ArmedScriptRow,
        symbol: &str,
        version: i64,
        bar_time: i64,
        now: i64,
        price: f64,
        error: &str,
    ) -> Result<(), sqlx::Error> {
        let message = format!(
            "Script \"{}\" was disarmed on the server after {DISARM_AFTER} limit failures: {error}",
            row.name
        );
        tracing::warn!(script = %row.id, user_id = row.user_id, %error, "server script disarmed");
        let drawing_id = format!("script_disarm:{}", row.id);
        let stored = sqlx::query(
            "INSERT INTO alert_events \
             (drawing_id, symbol, kind, price, ts, message, user_id, script_id, script_version, bar_time) \
             VALUES (?, ?, 'script_disarmed', ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&drawing_id)
        .bind(symbol)
        .bind(price)
        .bind(now)
        .bind(&message)
        .bind(row.user_id)
        .bind(&row.id)
        .bind(version)
        .bind(bar_time)
        .execute(&self.state.pool)
        .await?;
        self.state.announce(ServerEvent::Alert {
            id: stored.last_insert_rowid(),
            symbol: symbol.to_owned(),
            kind: "script_disarmed".to_owned(),
            price,
            ts: now,
            message: message.clone(),
            script_id: Some(row.id.clone()),
            script_version: Some(version),
            bar_time: Some(bar_time),
            user_id: row.user_id,
        });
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
        let notifiers = self.notifiers_for(row.user_id).await;
        let user_id = row.user_id;
        tokio::spawn(async move {
            notifier::notify_user(&notifiers, user_id, &notification).await;
        });
        Ok(())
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

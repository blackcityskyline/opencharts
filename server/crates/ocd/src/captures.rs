//! Capture orchestration (docs/ROADMAP.md → 42.9).
//!
//! A trade event turns the owner's `oc_journal_settings` into one request per
//! timeframe. A connected tab renders them; with no tab the requests wait
//! (48 h, then `expired`) and are served as soon as a socket registers.

use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc, Mutex,
};

use oc_core::journal_settings::{JournalSettings, KEY};
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};
use tokio::sync::mpsc;

use crate::{kv, now_seconds};

/// Requests older than this are not served any more.
pub const MAX_AGE_SECS: i64 = 48 * 60 * 60;
/// After this many failed renders the request is `failed`, with its reason.
pub const MAX_ATTEMPTS: i64 = 3;

struct Client {
    id: u64,
    tx: mpsc::Sender<String>,
    last_active: Arc<AtomicI64>,
    /// 69.3: whose tab this is; captures go only to their owner's tabs.
    user_id: Option<i64>,
}

/// Connected tabs, newest activity first. A capture goes to the one that was
/// active most recently; with none it stays pending.
#[derive(Default)]
pub struct CaptureHub {
    clients: Mutex<Vec<Client>>,
    next_id: AtomicI64,
}

impl CaptureHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// A slot for one socket. The returned reader feeds the socket; the clock
    /// is updated by the socket on every incoming frame.
    pub fn register(&self, user_id: Option<i64>) -> (u64, mpsc::Receiver<String>, Arc<AtomicI64>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) as u64 + 1;
        let (tx, rx) = mpsc::channel(64);
        let last_active = Arc::new(AtomicI64::new(now_seconds()));
        self.clients.lock().expect("capture clients").push(Client {
            id,
            tx,
            last_active: last_active.clone(),
            user_id,
        });
        (id, rx, last_active)
    }

    pub fn unregister(&self, id: u64) {
        self.clients
            .lock()
            .expect("capture clients")
            .retain(|client| client.id != id);
    }

    /// Deliver one message to the owner's most recently active tab (69.3).
    /// `false` means no tab of his took it, so the request stays pending.
    pub fn send(&self, message: &str, user_id: Option<i64>) -> bool {
        let mut clients = self.clients.lock().expect("capture clients");
        let Some(index) = clients
            .iter()
            .enumerate()
            .filter(|(_, client)| client.user_id == user_id)
            .max_by_key(|(_, client)| client.last_active.load(Ordering::Relaxed))
            .map(|(index, _)| index)
        else {
            return false;
        };
        match clients[index].tx.try_send(message.to_owned()) {
            Ok(()) => true,
            Err(_) => {
                // A full or closed queue means the tab is not reading; drop it
                // so the next request does not queue behind a dead socket.
                clients.remove(index);
                false
            }
        }
    }

    pub fn connected(&self) -> usize {
        self.clients.lock().expect("capture clients").len()
    }
}

pub struct CaptureService {
    pool: SqlitePool,
    hub: Arc<CaptureHub>,
}

impl CaptureService {
    pub fn new(pool: SqlitePool, hub: Arc<CaptureHub>) -> Self {
        CaptureService { pool, hub }
    }

    pub async fn settings(&self) -> JournalSettings {
        let raw = kv::get_value(&self.pool, None, KEY).await.ok().flatten();
        JournalSettings::from_kv(raw.as_deref())
    }

    /// Called when a trade opens or closes: create the missing requests and
    /// hand the pending ones to a tab. Returns how many were served.
    pub async fn on_event(&self, trade_id: &str, event: &str) -> Result<usize, String> {
        let settings = self.settings().await;
        if !settings.captures(event) {
            return Ok(0);
        }
        let row = sqlx::query(
            "SELECT symbol, opened_at, closed_at, COALESCE(view_state, '{}'), user_id              FROM trades WHERE id = ?",
        )
        .bind(trade_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let Some(row) = row else {
            return Ok(0);
        };
        let symbol: String = row.get(0);
        let opened_at: i64 = row.get(1);
        let closed_at: Option<i64> = row.get(2);
        let view_state: String = row.get(3);
        let user_id: Option<i64> = row.get(4);
        let event_at = if event == "exit" {
            closed_at.unwrap_or(opened_at)
        } else {
            opened_at
        };

        for tf in &settings.tfs {
            let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT id FROM capture_requests WHERE user_id IS ? AND symbol = ? AND tf = ? \
                 AND event_at = ?",
            )
            .bind(user_id)
            .bind(&symbol)
            .bind(tf)
            .bind(event_at)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
            if existing.is_none() {
                sqlx::query(
                    "INSERT INTO capture_requests (id, symbol, tf, event, event_at, view_state, \
                     status, created_at, user_id) VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
                )
                .bind(&id)
                .bind(&symbol)
                .bind(tf)
                .bind(event)
                .bind(event_at)
                .bind(&view_state)
                .bind(now_seconds())
                .bind(user_id)
                .execute(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
            }
            let request: String = sqlx::query_scalar(
                "SELECT id FROM capture_requests WHERE user_id IS ? AND symbol = ? AND tf = ? \
                 AND event_at = ?",
            )
            .bind(user_id)
            .bind(&symbol)
            .bind(tf)
            .bind(event_at)
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
            sqlx::query(
                "INSERT INTO trade_captures (trade_id, request_id) VALUES (?, ?) \
                 ON CONFLICT DO NOTHING",
            )
            .bind(trade_id)
            .bind(&request)
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        }
        self.serve_pending().await
    }

    /// Expire what is too old, then send every pending request to the newest
    /// tab. Nothing is sent (and nothing marked) while no tab is connected.
    pub async fn serve_pending(&self) -> Result<usize, String> {
        let now = now_seconds();
        sqlx::query(
            "UPDATE capture_requests SET status = 'expired' \
             WHERE status = 'pending' AND created_at < ?",
        )
        .bind(now - MAX_AGE_SECS)
        .execute(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        if self.hub.connected() == 0 {
            return Ok(0);
        }
        let settings = self.settings().await;
        let rows = sqlx::query(
            "SELECT id, symbol, tf, event, event_at, view_state, user_id FROM capture_requests \
             WHERE status = 'pending' ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let mut served = 0;
        for row in rows {
            let id: String = row.get("id");
            let trade = self.first_trade(&id).await?;
            let message = capture_message(&row, trade, &settings);
            // 69.3: a request goes only to a tab of the trade's owner.
            if self.hub.send(&message, row.get("user_id")) {
                sqlx::query(
                    "UPDATE capture_requests SET status = 'served', served_at = ? WHERE id = ?",
                )
                .bind(now_seconds())
                .bind(row.get::<String, _>("id"))
                .execute(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
                served += 1;
            }
        }
        Ok(served)
    }

    /// The trade whose levels the render draws. Two accounts sharing one
    /// request may differ by a tick; the oldest trade is the reference.
    async fn first_trade(&self, request_id: &str) -> Result<Option<Value>, String> {
        let row = sqlx::query(
            "SELECT t.id, t.side, t.tick_size, t.entry_avg, t.initial_stop, \
             t.initial_take, t.exit_avg, t.lots_total, t.risk_amount, t.status \
             FROM trade_captures tc JOIN trades t ON t.id = tc.trade_id \
             WHERE tc.request_id = ? ORDER BY t.opened_at, t.id LIMIT 1",
        )
        .bind(request_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(row.map(|row| {
            let tick: f64 = row.get::<String, _>("tick_size").parse().unwrap_or(0.0);
            let price = |ticks: i64| ticks as f64 * tick;
            let entry = price(row.get::<i64, _>("entry_avg"));
            let stop = row.get::<Option<i64>, _>("initial_stop").map(price);
            let take = row.get::<Option<i64>, _>("initial_take").map(price);
            let exit = row.get::<Option<i64>, _>("exit_avg").map(price);
            let risk = row.get::<Option<f64>, _>("risk_amount");
            let reward = match (risk, stop, take) {
                (Some(risk), Some(stop), Some(take)) if entry != stop => {
                    Some(risk * (take - entry).abs() / (entry - stop).abs())
                }
                _ => None,
            };
            json!({
                "id": row.get::<String, _>("id"),
                "side": if row.get::<String, _>("side") == "sell" { "short" } else { "long" },
                "entry": entry,
                "stop": stop,
                "take": take,
                "exit": exit,
                "lots": row.get::<f64, _>("lots_total"),
                "riskMoney": risk,
                "rewardMoney": reward,
                "status": row.get::<String, _>("status"),
            })
        }))
    }

    pub async fn request(&self, id: &str) -> Result<Option<Value>, String> {
        let row = sqlx::query(
            "SELECT id, symbol, tf, event, event_at, view_state, status, reason, attempts \
             FROM capture_requests WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        Ok(row.map(|row| {
            json!({
                "id": row.get::<String, _>("id"),
                "symbol": row.get::<String, _>("symbol"),
                "tf": row.get::<String, _>("tf"),
                "event": row.get::<String, _>("event"),
                "eventAt": row.get::<i64, _>("event_at"),
                "viewState": serde_json::from_str::<Value>(&row.get::<String, _>("view_state"))
                    .unwrap_or_else(|_| json!({})),
                "status": row.get::<String, _>("status"),
                "reason": row.get::<Option<String>, _>("reason"),
                "attempts": row.get::<i64, _>("attempts"),
            })
        }))
    }

    /// A render failed. Retry twice; the third failure is final.
    pub async fn fail(
        &self,
        id: &str,
        user_id: Option<i64>,
        reason: &str,
    ) -> Result<(&'static str, i64), String> {
        let attempts: i64 = sqlx::query_scalar(
            "UPDATE capture_requests SET attempts = attempts + 1, reason = ? \
             WHERE id = ? AND (? IS NULL OR user_id IS ?) RETURNING attempts",
        )
        .bind(reason)
        .bind(id)
        .bind(user_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no such capture".to_owned())?;
        if attempts >= MAX_ATTEMPTS {
            sqlx::query(
                "UPDATE capture_requests SET status = 'failed' \
                 WHERE id = ? AND (? IS NULL OR user_id IS ?)",
            )
            .bind(id)
            .bind(user_id)
            .bind(user_id)
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
            Ok(("failed", attempts))
        } else {
            // Pending again, so the next socket picks it up.
            sqlx::query(
                "UPDATE capture_requests SET status = 'pending' \
                 WHERE id = ? AND (? IS NULL OR user_id IS ?)",
            )
            .bind(id)
            .bind(user_id)
            .bind(user_id)
            .execute(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
            Ok(("pending", attempts))
        }
    }
}

fn capture_message(
    row: &sqlx::sqlite::SqliteRow,
    trade: Option<Value>,
    settings: &JournalSettings,
) -> String {
    let view_state: String = row.get("view_state");
    json!({
        "t": "capture",
        "request": {
            "id": row.get::<String, _>("id"),
            "symbol": row.get::<String, _>("symbol"),
            "tf": row.get::<String, _>("tf"),
            "event": row.get::<String, _>("event"),
            "eventAt": row.get::<i64, _>("event_at"),
            "viewState": serde_json::from_str::<Value>(&view_state).unwrap_or_else(|_| json!({})),
            "window": settings.window,
            "timezone": settings.timezone,
            "trade": trade,
        }
    })
    .to_string()
}

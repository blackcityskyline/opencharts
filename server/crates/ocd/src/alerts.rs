//! Server-side line alerts (docs/BACKEND.md → Alert engine).
//!
//! The drawings are the source of truth: `oc_drawings_<SYMBOL>` is reparsed
//! whenever the key changes, and a tick runs the same `detect_crossings` as
//! the browser. A symbol with an armed alert joins the always-on price stream,
//! so the alert fires with every tab closed. `fired_at` lives in SQLite, so a
//! restart does not re-fire what already fired inside the cooldown.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use axum::{
    extract::{Query, State},
    Extension, Json,
};
pub use oc_core::alerts::AlertEvent;
use oc_core::alerts::{
    detect_events, drawing_symbol, parse_drawings as parse_drawings_core, AlertCondition,
    DrawingLine, FiredAlert,
};
use serde::{Deserialize, Serialize};

use crate::{
    auth::ApiError,
    notifier::{self, Notification, Notifier},
    now_seconds, AppState, ServerEvent,
};

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    pub limit: Option<usize>,
    /// History of one alert: the drawing id that fired.
    #[serde(rename = "drawingId")]
    pub drawing_id: Option<String>,
}

/// Newest first; the log the terminal shows in the alerts tab.
type AlertEventRow = (
    i64,
    String,
    String,
    f64,
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
);

pub async fn events(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Query(query): Query<EventsQuery>,
) -> Result<Json<Vec<AlertEvent>>, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let limit = query.limit.unwrap_or(50).clamp(1, 500) as i64;
    let rows: Vec<AlertEventRow> = if let Some(drawing_id) = query.drawing_id.as_deref() {
        sqlx::query_as(
            "SELECT id, symbol, kind, price, ts, message, drawing_id, condition, script_id, script_version, bar_time \
             FROM alert_events WHERE user_id = ? AND drawing_id = ? \
             ORDER BY ts DESC, id DESC LIMIT ?",
        )
        .bind(user_id)
        .bind(drawing_id)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?
    } else {
        sqlx::query_as(
            "SELECT id, symbol, kind, price, ts, message, drawing_id, condition, script_id, script_version, bar_time \
             FROM alert_events WHERE user_id = ? ORDER BY ts DESC, id DESC LIMIT ?",
        )
        .bind(user_id)
        .bind(limit)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?
    };

    Ok(Json(
        rows.into_iter()
            .map(
                |(
                    id,
                    symbol,
                    kind,
                    price,
                    ts,
                    message,
                    drawing_id,
                    condition,
                    script_id,
                    script_version,
                    bar_time,
                )| {
                    AlertEvent {
                        id,
                        symbol,
                        kind,
                        price,
                        ts,
                        message,
                        drawing_id,
                        condition,
                        script_id,
                        script_version,
                        bar_time,
                    }
                },
            )
            .collect(),
    ))
}

/// Per-symbol state, rebuilt from the kv store as drawings change.
pub struct Engine {
    state: AppState,
    /// 69.3: the user whose drawings this engine watches (the owner today).
    user_id: i64,
    notifiers: Vec<Arc<dyn Notifier>>,
    drawings: HashMap<String, Vec<DrawingLine>>,
    /// Drawings whose symbol the fetched lists cannot resolve yet. Kept, not
    /// dropped: the list may land after the engine starts (26.2).
    pending: HashMap<String, Vec<DrawingLine>>,
    /// Symbols this engine added to the price-stream interest set.
    armed: HashSet<String>,
    fired_at: HashMap<String, i64>,
    prev_mid: HashMap<String, f64>,
}

impl Engine {
    pub async fn load(
        state: AppState,
        notifiers: Vec<Arc<dyn Notifier>>,
    ) -> Result<Self, sqlx::Error> {
        Self::load_with(state, notifiers, HashSet::new()).await
    }

    /// Reload from kv, keeping `armed` as the previous engine's claims so a
    /// rebuild neither adds a second reference nor leaks a symbol it no longer
    /// arms (23.15).
    async fn load_with(
        state: AppState,
        notifiers: Vec<Arc<dyn Notifier>>,
        armed: HashSet<String>,
    ) -> Result<Self, sqlx::Error> {
        let user_id = crate::auth::resolve_owner(&state)
            .await
            .ok()
            .flatten()
            .unwrap_or(0);
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT key, value FROM kv WHERE key LIKE 'oc_drawings_%' AND user_id = ?",
        )
        .bind(user_id)
        .fetch_all(&state.pool)
        .await?;

        let mut drawings: HashMap<String, Vec<DrawingLine>> = HashMap::new();
        let mut pending: HashMap<String, Vec<DrawingLine>> = HashMap::new();
        for (key, value) in rows {
            let Some(symbol) = drawing_symbol(&key) else {
                continue;
            };
            let Some(lines) = parse_drawings(&value) else {
                continue;
            };
            match state.interest().id_of(&symbol) {
                Some(instrument) => {
                    drawings.insert(instrument, lines);
                }
                // The venue's list has not landed yet; rechecked when it does.
                // A genuinely unknown or halted symbol simply never resolves.
                None => {
                    tracing::debug!(%symbol, "alert waits for its instrument list");
                    pending.insert(symbol, lines);
                }
            }
        }

        let fired: Vec<(String, i64)> =
            sqlx::query_as("SELECT drawing_id, fired_at FROM alert_fired WHERE user_id = ?")
                .bind(user_id)
                .fetch_all(&state.pool)
                .await?;

        let mut engine = Self {
            state,
            user_id,
            notifiers,
            drawings,
            pending,
            armed,
            fired_at: fired.into_iter().collect(),
            prev_mid: HashMap::new(),
        };
        let symbols: Vec<String> = engine.drawings.keys().cloned().collect();
        let current: HashSet<String> = symbols.iter().cloned().collect();
        for symbol in symbols {
            engine.sync_interest(&symbol);
        }
        // A key deleted while the engine was away is not visited above, so its
        // claim on the stream would survive forever.
        let vanished: Vec<String> = engine.armed.difference(&current).cloned().collect();
        if !vanished.is_empty() {
            engine.state.interest().remove(&vanished);
            for instrument in &vanished {
                engine.armed.remove(instrument);
            }
        }
        Ok(engine)
    }

    /// An instrument list landed: drawings that could not resolve are retried.
    /// Cheap — only the few symbols waiting on a list are visited.
    fn resolve_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let mut resolved = Vec::new();
        for symbol in self.pending.keys() {
            if let Some(instrument) = self.state.interest().id_of(symbol) {
                resolved.push((symbol.clone(), instrument));
            }
        }
        for (symbol, instrument) in resolved {
            if let Some(lines) = self.pending.remove(&symbol) {
                tracing::info!(%instrument, "alert armed after its instrument list arrived");
                self.drawings.insert(instrument.clone(), lines);
                self.sync_interest(&instrument);
            }
        }
    }

    /// Consume one broadcast event; kv rebuilds the index, ticks cross it.
    pub async fn handle(&mut self, event: ServerEvent) {
        match event {
            ServerEvent::Kv { key, user_id, .. } => {
                // The alert engine watches the owner's drawings (69.3); a
                // second user's lines are his own engine's business, later.
                let owner = crate::auth::resolve_owner(&self.state).await.ok().flatten();
                if owner == Some(user_id) {
                    if let Some(symbol) = drawing_symbol(&key) {
                        self.refresh(&symbol, &key).await;
                    }
                }
            }
            ServerEvent::Tick {
                instrument,
                bid,
                ask,
                ts,
            } => self.tick(&instrument, bid, ask, ts).await,
            _ => {}
        }
    }

    async fn refresh(&mut self, symbol: &str, key: &str) {
        let Some(instrument) = self.state.interest().id_of(symbol) else {
            tracing::warn!(%symbol, "alert ignored: symbol is not tradable");
            return;
        };
        let value: Option<String> = sqlx::query_scalar(
            "SELECT value FROM kv WHERE key = ? AND deleted = 0 AND user_id = ?",
        )
        .bind(key)
        .bind(self.user_id)
        .fetch_optional(&self.state.pool)
        .await
        .ok()
        .flatten();
        let drawings = value
            .as_deref()
            .and_then(parse_drawings)
            .unwrap_or_default();
        if drawings.is_empty() {
            self.drawings.remove(&instrument);
            self.prev_mid.remove(&instrument);
        } else {
            self.drawings.insert(instrument.clone(), drawings);
        }
        self.sync_interest(&instrument);
    }

    /// Keep the price stream subscribed exactly while an alert is armed.
    fn sync_interest(&mut self, instrument: &str) {
        let should = self
            .drawings
            .get(instrument)
            .is_some_and(|lines| lines.iter().any(|line| line.alert_enabled));

        if should && self.armed.insert(instrument.to_owned()) {
            self.state.interest().add(&[instrument.to_owned()]);
        } else if !should && self.armed.remove(instrument) {
            self.state.interest().remove(&[instrument.to_owned()]);
        }
    }

    async fn tick(&mut self, instrument: &str, bid: f64, ask: f64, ts: i64) {
        let Some(drawings) = self.drawings.get(instrument).cloned() else {
            return;
        };
        let mid = (bid + ask) / 2.0;
        let Some(prev_mid) = self.prev_mid.insert(instrument.to_owned(), mid) else {
            return;
        };
        let now = if ts > 0 { ts } else { now_seconds() };

        let fired = detect_events(&drawings, prev_mid, mid, now, &mut self.fired_at);
        for event in fired {
            self.record(event, instrument, now, mid > prev_mid).await;
        }
    }

    async fn record(&self, event: FiredAlert<'_>, instrument: &str, ts: i64, up: bool) {
        let drawing = event.drawing;
        let symbol = instrument.to_owned();
        // The same precision as the Telegram body, so the log does not print
        // `1.0845199999999998` for a computed trendline level (70.3 batch D).
        let decimals = self.state.interest().decimals(&symbol).unwrap_or(2) as usize;
        let price = event.price;
        let condition = event.condition;
        let verb = match condition {
            AlertCondition::CrossUp if drawing.alert_condition.is_none() => "crossed",
            AlertCondition::CrossDown if drawing.alert_condition.is_none() => "crossed",
            AlertCondition::CrossUp => "crossed up",
            AlertCondition::CrossDown => "crossed down",
            AlertCondition::Enter => "entered",
            AlertCondition::Leave => "left",
        };
        let message = drawing
            .alert_message
            .clone()
            .unwrap_or_else(|| format!("{symbol} {verb} {} at {price:.decimals$}", drawing.kind));

        let inserted = match sqlx::query(
            "INSERT INTO alert_events (drawing_id, symbol, kind, price, ts, message, user_id, condition)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&drawing.id)
        .bind(&symbol)
        .bind(&drawing.kind)
        .bind(price)
        .bind(ts)
        .bind(&message)
        .bind(self.user_id)
        .bind(condition.as_str())
        .execute(&self.state.pool)
        .await
        {
            Ok(result) => result,
            Err(error) => {
                tracing::error!(%error, drawing = %drawing.id, "alert event not stored");
                return;
            }
        };

        let fired_upsert = async {
            let updated = sqlx::query(
                "UPDATE alert_fired SET fired_at = ? WHERE drawing_id = ? AND user_id = ?",
            )
            .bind(ts)
            .bind(&drawing.id)
            .bind(self.user_id)
            .execute(&self.state.pool)
            .await?;
            if updated.rows_affected() == 0 {
                sqlx::query(
                    "INSERT INTO alert_fired (drawing_id, fired_at, user_id) VALUES (?, ?, ?)",
                )
                .bind(&drawing.id)
                .bind(ts)
                .bind(self.user_id)
                .execute(&self.state.pool)
                .await?;
            }
            Ok::<(), sqlx::Error>(())
        };
        if let Err(error) = fired_upsert.await {
            tracing::error!(%error, drawing = %drawing.id, "alert cooldown not stored");
        }

        let id = inserted.last_insert_rowid();
        self.state.announce(ServerEvent::Alert {
            id,
            symbol: symbol.clone(),
            kind: drawing.kind.clone(),
            price,
            ts,
            message: message.clone(),
            script_id: None,
            script_version: None,
            bar_time: None,
            user_id: self.user_id,
        });

        if !self.notifiers.is_empty() {
            let notification = Notification {
                symbol,
                kind: drawing.kind.clone(),
                price,
                ts,
                // Only the drawing's own text overrides the notifier's built
                // text, which is rounded and carries the arrow and MSK time
                // (24.6). The event log keeps a readable message regardless.
                message: drawing.alert_message.clone().unwrap_or_default(),
                up,
                decimals: self.state.interest().decimals(instrument).unwrap_or(5),
            };
            let notifiers = self.notifiers.clone();
            tokio::spawn(async move { notifier::notify_all(&notifiers, &notification).await });
        }
    }
}

/// Parse one symbol's drawings, logging skipped ids; pure parsing lives in oc-core.
fn parse_drawings(value: &str) -> Option<Vec<DrawingLine>> {
    let (drawings, skipped) = parse_drawings_core(value)?;
    for (id, error) in skipped {
        tracing::warn!(drawing = %id, "drawing ignored: {error}");
    }
    Some(drawings)
}

/// Run the engine until the process exits. Loads the index before listening,
/// so a change written while the process was down is honoured.
pub fn spawn(state: AppState, notifiers: Vec<Arc<dyn Notifier>>) {
    tokio::spawn(async move {
        // Wait for at least one list, then load. Drawings of a venue whose
        // list is still in flight stay pending and are retried when it lands.
        while !state.interest().has_instruments() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let mut engine = match Engine::load(state.clone(), notifiers.clone()).await {
            Ok(engine) => engine,
            Err(error) => {
                tracing::error!(%error, "alert engine could not load");
                return;
            }
        };
        let mut events = state.subscribe();
        let mut ticks = state.ticks().subscribe();
        let mut changes = state.interest().watch();
        // A list may have landed between the load and this subscription.
        engine.resolve_pending();
        loop {
            tokio::select! {
                // Conflated: read the newest value of every armed symbol. A
                // crossing between the previous and the current observation is
                // still detected, and tick volume can never make this rebuild.
                changed = ticks.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let armed: Vec<String> = engine.armed.iter().cloned().collect();
                    for instrument in armed {
                        if let Some(tick) = state.ticks().latest(&instrument) {
                            engine
                                .handle(ServerEvent::Tick {
                                    instrument: tick.instrument,
                                    bid: tick.bid,
                                    ask: tick.ask,
                                    ts: tick.ts,
                                })
                                .await;
                        }
                    }
                }
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    engine.resolve_pending();
                }
                event = events.recv() => match event {
                Ok(event) => engine.handle(event).await,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "alert engine lagged; rebuilding from kv");
                    engine = match Engine::load_with(
                        state.clone(),
                        notifiers.clone(),
                        engine.armed.clone(),
                    )
                    .await
                    {
                        Ok(engine) => engine,
                        Err(error) => {
                            tracing::error!(%error, "alert engine could not rebuild");
                            return;
                        }
                    };
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_keys_map_to_the_terminal_symbol() {
        assert_eq!(
            drawing_symbol("oc_drawings_EURUSD").as_deref(),
            Some("EURUSD")
        );
        assert_eq!(
            drawing_symbol("oc_drawings_XAU_USD").as_deref(),
            Some("XAU_USD")
        );
        assert_eq!(drawing_symbol("oc_indicators"), None);
        assert_eq!(drawing_symbol("oc_drawings_"), None);
    }

    async fn store(state: &AppState, key: &str, alert_enabled: bool) {
        let value = serde_json::json!([{
            "id": "h1",
            "type": "horizontal",
            "price": 1.2,
            "alertEnabled": alert_enabled,
            "color": "#fff",
        }])
        .to_string();
        let user_id = crate::auth::resolve_owner(state)
            .await
            .ok()
            .flatten()
            .expect("owner");
        let updated =
            sqlx::query("UPDATE kv SET value = ?, rev = rev + 1 WHERE key = ? AND user_id = ?")
                .bind(&value)
                .bind(key)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .expect("kv seed");
        if updated.rows_affected() == 0 {
            sqlx::query(
                "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, ?, ?, 1, 0)",
            )
            .bind(user_id)
            .bind(key)
            .bind(value)
            .execute(&state.pool)
            .await
            .expect("kv seed");
        }
    }

    fn instrument(name: &str) -> crate::oanda::Instrument {
        crate::oanda::Instrument {
            market_hours: None,
            name: name.to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: name.replace('_', "/"),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.05,
        }
    }

    #[tokio::test]
    async fn a_rebuild_keeps_one_claim_and_drops_disarmed_symbols() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.interest().set_instruments(&[instrument("EUR_USD")]);
        store(&state, "oc_drawings_EURUSD", true).await;
        let engine = Engine::load(state.clone(), vec![]).await.expect("engine");
        assert_eq!(state.interest().all(), ["EUR_USD"]);

        // Rebuild while the alert is still armed: no second reference.
        let engine = Engine::load_with(state.clone(), vec![], engine.armed.clone())
            .await
            .expect("rebuild");
        assert_eq!(state.interest().all(), ["EUR_USD"]);

        // Disabled, then rebuilt: the claim is gone, not left half-counted.
        store(&state, "oc_drawings_EURUSD", false).await;
        let _engine = Engine::load_with(state.clone(), vec![], engine.armed.clone())
            .await
            .expect("rebuild");
        assert!(state.interest().all().is_empty());
    }

    #[tokio::test]
    async fn a_rebuild_drops_a_vanished_drawing_key() {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.interest().set_instruments(&[instrument("EUR_USD")]);
        store(&state, "oc_drawings_EURUSD", true).await;
        let engine = Engine::load(state.clone(), vec![]).await.expect("engine");
        assert_eq!(state.interest().all(), ["EUR_USD"]);

        sqlx::query("DELETE FROM kv WHERE key = 'oc_drawings_EURUSD'")
            .execute(&state.pool)
            .await
            .expect("delete");
        let _engine = Engine::load_with(state.clone(), vec![], engine.armed.clone())
            .await
            .expect("rebuild");
        assert!(state.interest().all().is_empty());
    }

    #[test]
    fn a_broken_drawing_list_is_ignored_not_fatal() {
        assert!(parse_drawings("not json").is_none());
        assert_eq!(parse_drawings("[]"), Some(Vec::new()));
    }

    #[test]
    fn one_bad_drawing_does_not_discard_its_siblings() {
        let value = serde_json::json!([
            {
                "id": "ok",
                "type": "horizontal",
                "price": 1.2,
                "alertEnabled": true,
                "color": "#fff",
            },
            {"id": "bad", "type": "horizontal", "price": "not a number"},
        ])
        .to_string();

        let drawings = parse_drawings(&value).expect("list");
        assert_eq!(drawings.len(), 1);
        assert_eq!(drawings[0].id, "ok");
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewBody {
    pub symbol: String,
    pub days: i64,
    pub drawing: DrawingLine,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PreviewEvent {
    pub ts: i64,
    pub price: f64,
    pub condition: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewReply {
    pub symbol: String,
    pub drawing_id: String,
    pub days: i64,
    pub from: i64,
    pub to: i64,
    pub bars: usize,
    pub count: usize,
    /// Preview basis: close-to-close on archived M1 bars (not intrabar wicks).
    pub basis: &'static str,
    pub events: Vec<PreviewEvent>,
}

/// 64.6: what would have fired in the last N days, evaluated on the archive.
pub async fn preview(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(body): Json<PreviewBody>,
) -> Result<Json<PreviewReply>, ApiError> {
    crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    if !(1..=366).contains(&body.days) {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_request",
            "`days` must be between 1 and 366",
        ));
    }
    if body.symbol.trim().is_empty() {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_request",
            "`symbol` is required",
        ));
    }
    let mut drawing = body.drawing;
    drawing.alert_enabled = true;
    let to = state.clock_now();
    let from = to.saturating_sub(body.days.saturating_mul(86_400));
    let id = crate::archive::canonical_id(&body.symbol);
    let (source, symbol) = match body.source.as_deref() {
        Some(source) if !source.trim().is_empty() => (source, symbol_part(&id)),
        _ => crate::archive::split_id(&id),
    };
    let bars = crate::archive::Archive::new(state.reader().clone())
        .read(source, symbol, from, to, crate::archive::Timeframe::M1)
        .await
        .map_err(ApiError::internal)?;
    let mut fired_at = HashMap::new();
    let mut events = Vec::new();
    let mut previous: Option<f64> = None;
    for bar in &bars {
        if let Some(prev) = previous {
            for event in detect_events(
                std::slice::from_ref(&drawing),
                prev,
                bar.close,
                bar.time,
                &mut fired_at,
            ) {
                events.push(PreviewEvent {
                    ts: bar.time,
                    price: event.price,
                    condition: event.condition.as_str().to_owned(),
                });
            }
        }
        previous = Some(bar.close);
    }
    Ok(Json(PreviewReply {
        symbol: symbol.to_owned(),
        drawing_id: drawing.id,
        days: body.days,
        from,
        to,
        bars: bars.len(),
        count: events.len(),
        basis: "m1_close",
        events,
    }))
}

fn symbol_part(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, symbol)| symbol)
}

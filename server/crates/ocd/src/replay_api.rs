//! Replay paper sessions on a lab account (docs/ROADMAP.md → 78.2).
//!
//! A replay session owns the bars it reveals: each bar is fed to the lab
//! account's paper broker with the bar's replay timestamp, so orders fill at
//! the cursor price with the account's cost model, protective orders follow the
//! revealed high/low, and the journal records the trade with replay time and a
//! link to the session. Ending keeps the trades; discarding restores the broker
//! snapshot taken when the session started and removes its trades.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use oc_core::broker::{BrokerAdapter, CostModel, ExecutionSpec, PaperBroker};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;

use crate::{accounts, auth::ApiError, auth::AuthInfo, broker::BrokerStore, paper, AppState};

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such replay session")
}

async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// Accepts epoch milliseconds, epoch seconds, or a decimal/ISO timestamp.
fn stamp_ms(value: &Value) -> Option<i64> {
    let ms = match value {
        Value::Number(number) => {
            let raw = number.as_f64()?;
            if raw < 1e12 {
                raw * 1000.0
            } else {
                raw
            }
        }
        Value::String(text) => {
            if let Ok(numeric) = text.trim().parse::<f64>() {
                if numeric < 1e12 {
                    numeric * 1000.0
                } else {
                    numeric
                }
            } else {
                chrono::DateTime::parse_from_rfc3339(text.trim())
                    .ok()?
                    .timestamp_millis() as f64
            }
        }
        _ => return None,
    };
    ms.is_finite().then_some(ms.round() as i64)
}

fn stamp_seconds(value: &Value) -> Option<i64> {
    stamp_ms(value).map(|ms| ms / 1000)
}

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: String,
    account_id: String,
    symbol: String,
    session_date: String,
    cursor_ts: Option<i64>,
    last_price: Option<f64>,
    status: String,
    created_at: i64,
}

fn view(row: SessionRow, trade_count: i64) -> Value {
    json!({
        "id": row.id,
        "accountId": row.account_id,
        "symbol": row.symbol,
        "sessionDate": row.session_date,
        "cursorTimestamp": row.cursor_ts.map(|ts| ts * 1000),
        "lastPrice": row.last_price,
        "status": row.status,
        "createdAt": row.created_at,
        "tradeCount": trade_count,
    })
}

async fn load(state: &AppState, user_id: i64, id: &str) -> Result<(SessionRow, i64), ApiError> {
    let row = sqlx::query_as::<_, SessionRow>(
        "SELECT id, account_id, symbol, session_date, cursor_ts, last_price, status, created_at \
         FROM replay_sessions WHERE id = ? AND user_id = ?",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(not_found)?;
    let trades: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM replay_session_trades WHERE session_id = ?")
            .bind(id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    Ok((row, trades))
}

async fn view_of(state: &AppState, user_id: i64, id: &str) -> Result<Value, ApiError> {
    let (row, count) = load(state, user_id, id).await?;
    Ok(view(row, count))
}

async fn ensure_lab(
    state: &AppState,
    user_id: i64,
    account_id: &str,
) -> Result<accounts::StoredAccount, ApiError> {
    let account = accounts::require(&state.pool, Some(user_id), account_id).await?;
    if account.platform != "paper" {
        return Err(bad(
            "a replay session belongs to a lab (paper) account only",
        ));
    }
    if account.status == "finished" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_finished",
            "a finished lab account is read-only",
        ));
    }
    Ok(account)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub account_id: String,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub session_date: Option<String>,
    #[serde(default)]
    pub cursor_timestamp: Option<Value>,
}

/// `POST /api/replay/sessions`: open a replay session on one lab account.
pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    ensure_lab(&state, user_id, &body.account_id).await?;
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &body.account_id).await?;
    let before = {
        let broker = cell.lock().await;
        serde_json::to_string(&*broker).map_err(ApiError::internal)?
    };
    // Only one active replay per account: an older one ends (its trades stay).
    sqlx::query(
        "UPDATE replay_sessions SET status = 'ended', updated_at = ? \
         WHERE account_id = ? AND user_id = ? AND status = 'active'",
    )
    .bind(crate::now_seconds())
    .bind(&body.account_id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let symbol = body
        .symbol
        .as_deref()
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .unwrap_or("EURUSD")
        .to_ascii_uppercase();
    let session_date = body
        .session_date
        .as_deref()
        .map(str::trim)
        .filter(|date| !date.is_empty())
        .unwrap_or("1970-01-01")
        .to_owned();
    let now = crate::now_seconds();
    let cursor_ts = body.cursor_timestamp.as_ref().and_then(stamp_seconds);
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO replay_sessions \
         (id, user_id, account_id, symbol, session_date, cursor_ts, last_price, status, \
          broker_before, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, NULL, 'active', ?, ?, ?)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(&body.account_id)
    .bind(&symbol)
    .bind(&session_date)
    .bind(cursor_ts)
    .bind(&before)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    crate::links::insert_on(
        &mut tx,
        user_id,
        "session",
        &id,
        "account",
        &body.account_id,
        "context",
        "owner",
    )
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(view_of(&state, user_id, &id).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub account_id: Option<String>,
}

/// `GET /api/replay/sessions?accountId=...`: newest first, with trade counts.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows = match query.account_id.as_deref() {
        Some(account) => sqlx::query(
            "SELECT s.id, s.account_id, s.symbol, s.session_date, s.cursor_ts, s.last_price, \
                    s.status, s.created_at, \
                    (SELECT COUNT(*) FROM replay_session_trades rt WHERE rt.session_id = s.id) \
             FROM replay_sessions s WHERE s.user_id = ? AND s.account_id = ? \
             ORDER BY s.created_at DESC, s.id DESC LIMIT 50",
        )
        .bind(user_id)
        .bind(account)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?,
        None => sqlx::query(
            "SELECT s.id, s.account_id, s.symbol, s.session_date, s.cursor_ts, s.last_price, \
                    s.status, s.created_at, \
                    (SELECT COUNT(*) FROM replay_session_trades rt WHERE rt.session_id = s.id) \
             FROM replay_sessions s WHERE s.user_id = ? \
             ORDER BY s.created_at DESC, s.id DESC LIMIT 50",
        )
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?,
    };
    Ok(Json(
        rows.into_iter()
            .map(|row| {
                let count: i64 = row.get(8);
                view(
                    SessionRow {
                        id: row.get(0),
                        account_id: row.get(1),
                        symbol: row.get(2),
                        session_date: row.get(3),
                        cursor_ts: row.get(4),
                        last_price: row.get(5),
                        status: row.get(6),
                        created_at: row.get(7),
                    },
                    count,
                )
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub cursor_timestamp: Option<Value>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub session_date: Option<String>,
}

/// `PATCH /api/replay/sessions/{id}`: move the cursor, rename, or end.
pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let _ = load(&state, user_id, &id).await?;
    if let Some(status) = &body.status {
        if status != "active" && status != "ended" {
            return Err(bad("`status` must be active or ended"));
        }
    }
    let cursor = body.cursor_timestamp.as_ref().and_then(stamp_seconds);
    sqlx::query(
        "UPDATE replay_sessions SET \
           cursor_ts = COALESCE(?, cursor_ts), \
           status = COALESCE(?, status), \
           symbol = COALESCE(?, symbol), \
           session_date = COALESCE(?, session_date), \
           updated_at = ? \
         WHERE id = ? AND user_id = ?",
    )
    .bind(cursor)
    .bind(body.status.as_deref())
    .bind(
        body.symbol
            .as_deref()
            .map(str::trim)
            .filter(|symbol| !symbol.is_empty())
            .map(str::to_ascii_uppercase),
    )
    .bind(body.session_date.as_deref())
    .bind(crate::now_seconds())
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(view_of(&state, user_id, &id).await?))
}

#[derive(Deserialize)]
pub struct Bar {
    pub t: Value,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
}

#[derive(Deserialize)]
pub struct BarsBody {
    pub bars: Vec<Bar>,
}

/// `POST /api/replay/sessions/{id}/bars`: feed the newly revealed bars to the
/// lab account's broker in replay time.
pub async fn bars(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<BarsBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let (session, _) = load(&state, user_id, &id).await?;
    if session.status != "active" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "replay_ended",
            "the replay session has ended",
        ));
    }
    if body.bars.is_empty() {
        return Ok(Json(view_of(&state, user_id, &id).await?));
    }
    let account = ensure_lab(&state, user_id, &session.account_id).await?;
    let first_ts = body
        .bars
        .first()
        .and_then(|bar| stamp_seconds(&bar.t))
        .ok_or_else(|| bad("every replay bar needs a timestamp"))?;
    let cost_override = if account.cost_profile.is_empty() {
        None
    } else {
        let cost = crate::costs::resolve(
            &state,
            Some(user_id),
            &account.cost_profile,
            &session.symbol,
            first_ts,
        )
        .await?;
        Some(CostModel {
            spread: "fixed".to_owned(),
            spread_pips: cost.spread_pips,
            commission_per_lot: cost.commission_per_lot,
            swap: cost.swap,
            swap_long: 0.0,
            swap_short: 0.0,
            slippage_pips: cost.slippage_pips,
        })
    };
    let spec = paper::symbol_spec(&state, &session.symbol)
        .ok_or_else(|| bad(format!("no contract spec for {}", session.symbol)))?;
    let rules = paper::lot_rules(&state, &session.symbol);
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &session.account_id).await?;
    let (events, snapshot, last_ts, last_price) = {
        let mut broker = cell.lock().await;
        broker.set_symbol_spec(&session.symbol, spec);
        broker.set_execution_spec(
            &session.symbol,
            ExecutionSpec {
                tick_size: spec.tick_size,
                tick_value: spec.tick_value,
                contract_size: spec.contract_size,
                lot_step: rules.lot_step,
                min_lot: rules.min_lot,
                max_lot: rules.max_lot,
                min_stop: rules.min_stop,
            },
        );
        broker.set_leverage(account.leverage);
        if let Some(costs) = cost_override {
            broker.set_costs(costs);
        } else {
            broker.set_costs(account.cost_model.clone());
        }
        paper::learn_quotes(&state, &mut broker);
        let mut last_ts = session.cursor_ts.unwrap_or(first_ts);
        let mut last_price = session.last_price;
        for bar in &body.bars {
            let Some(ts) = stamp_seconds(&bar.t) else {
                continue;
            };
            if session.cursor_ts.is_some_and(|cursor| ts < cursor) {
                // Replay time only moves forward; an out-of-order bar cannot
                // rewrite a fill or a protective exit already revealed.
                continue;
            }
            let prices = [bar.o, bar.h, bar.l, bar.c];
            if prices
                .iter()
                .any(|price| !price.is_finite() || *price <= 0.0)
            {
                continue;
            }
            broker.set_time(ts);
            for price in prices {
                // The bar's price is the mid; the account's cost model adds
                // the spread/slippage around it.
                broker.on_tick_at(&session.symbol, price, price, ts);
            }
            last_ts = ts;
            last_price = Some(bar.c);
        }
        (broker.events(), broker.clone(), last_ts, last_price)
    };
    store
        .save(&session.account_id, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(&state, &session.account_id, &snapshot, &events).await;
    sqlx::query(
        "UPDATE replay_sessions SET cursor_ts = ?, last_price = ?, updated_at = ? \
         WHERE id = ? AND user_id = ?",
    )
    .bind(last_ts)
    .bind(last_price)
    .bind(crate::now_seconds())
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(view_of(&state, user_id, &id).await?))
}

/// `POST /api/replay/sessions/{id}/end`: stop the replay and keep its trades.
pub async fn end(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let _ = load(&state, user_id, &id).await?;
    sqlx::query(
        "UPDATE replay_sessions SET status = 'ended', updated_at = ? WHERE id = ? AND user_id = ?",
    )
    .bind(crate::now_seconds())
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(view_of(&state, user_id, &id).await?))
}

/// `DELETE /api/replay/sessions/{id}`: remove the session's trades and restore
/// the lab account's book to the snapshot taken when the session began.
pub async fn discard(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let row = sqlx::query(
        "SELECT account_id, broker_before, created_at FROM replay_sessions \
         WHERE id = ? AND user_id = ?",
    )
    .bind(&id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(not_found)?;
    let account_id: String = row.get(0);
    let before: String = row.get(1);
    let created_at: i64 = row.get(2);
    let trade_ids: Vec<String> =
        sqlx::query_scalar("SELECT trade_id FROM replay_session_trades WHERE session_id = ?")
            .bind(&id)
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    // Restore the pre-session book only when nothing else touched the account
    // since this session began; discarding an old session must not wipe later
    // live trades or a newer replay.
    let newer_activity: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM trades t WHERE t.account_id = ? AND t.user_id = ? \
         AND t.created_at > ? AND NOT EXISTS (\
           SELECT 1 FROM replay_session_trades rt \
           WHERE rt.session_id = ? AND rt.trade_id = t.id         )",
    )
    .bind(&account_id)
    .bind(user_id)
    .bind(created_at)
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let newer_session: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM replay_sessions WHERE account_id = ? AND user_id = ? \
         AND created_at > ? AND id <> ?",
    )
    .bind(&account_id)
    .bind(user_id)
    .bind(created_at)
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let restore = newer_activity == 0 && newer_session == 0;
    let broker = if restore {
        Some(serde_json::from_str::<PaperBroker>(&before).map_err(ApiError::internal)?)
    } else {
        None
    };
    let store = BrokerStore::new(state.pool.clone());

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    if let Some(broker) = &broker {
        store
            .save_in(&mut tx, &account_id, broker)
            .await
            .map_err(ApiError::internal)?;
    }
    sqlx::query(
        "DELETE FROM links WHERE user_id = ? AND \
         ((from_kind = 'session' AND from_id = ?) OR (to_kind = 'session' AND to_id = ?))",
    )
    .bind(user_id)
    .bind(&id)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    for trade_id in &trade_ids {
        sqlx::query("DELETE FROM trades WHERE id = ? AND user_id = ?")
            .bind(trade_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }
    sqlx::query("DELETE FROM replay_session_trades WHERE session_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM replay_sessions WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    if let Some(broker) = broker {
        state.paper().insert(&account_id, broker).await;
    }
    Ok(Json(json!({
        "deleted": true,
        "trades": trade_ids.len(),
    })))
}

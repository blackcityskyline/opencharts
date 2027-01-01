//! The lab dashboard's read side (docs/ROADMAP.md → 52.4).
//!
//! The journal endpoints already answer "what did this account trade" and the
//! trading endpoints "what is in the book"; this module is the one page that
//! needs both plus the equity record of 52.2, in one round trip per screen.
//! Everything here is read-only: a lab page cannot place an order.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension, Json,
};
use oc_core::broker::{AccountingMode, BrokerAdapter};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;

use crate::{
    accounts::{self, AccountView, CreateBody},
    auth::{ApiError, AuthInfo},
    broker::BrokerStore,
    paper, AppState,
};

/// One line of the account list: the row, the book's headline and how far it
/// is below its funded reference.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabRow {
    pub account: AccountView,
    pub balance: f64,
    pub equity: f64,
    pub open_positions: usize,
    /// `initial_balance - equity`; negative while the account is up.
    pub drawdown: f64,
}

async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// `GET /api/lab/accounts`: the caller's paper accounts, one row each (69.3).
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<LabRow>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM accounts WHERE platform = 'paper' AND user_id = ? ORDER BY created_at, id",
    )
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(rows_of(&state, Some(user_id), ids).await?))
}

/// The same rows for a known id list: an MCP token asks for the accounts it
/// owns, so the shared list (and its one-broker-load per account) never runs
/// over another tenant's account.
pub async fn rows_of(
    state: &AppState,
    user_id: Option<i64>,
    ids: Vec<String>,
) -> Result<Vec<LabRow>, ApiError> {
    let store = BrokerStore::new(state.pool.clone());
    // One read of the proxy labels for the whole list, not two per row (66.5).
    let labels = crate::net::labels(state).await;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let account = accounts::require(&state.pool, user_id, &id).await?;
        let cell = state.paper().broker(&store, &id).await?;
        let (balance, equity, initial, open) = {
            let broker = cell.lock().await;
            let (balance, equity) = broker
                .balance(&id)
                .map(|reading| (reading.balance, reading.equity))
                .unwrap_or_default();
            (
                balance,
                equity,
                broker.initial_balance(),
                broker.positions(&id).len(),
            )
        };
        rows.push(LabRow {
            account: accounts::view_with(state, account, &labels).await,
            balance,
            equity,
            open_positions: open,
            drawdown: initial - equity,
        });
    }
    Ok(rows)
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
struct EquityRow {
    ts: i64,
    period: i64,
    kind: String,
    balance: f64,
    equity: f64,
}

/// `GET /api/lab/accounts/:id`: the account page in one answer — the row, the
/// book and the equity record.
pub async fn get(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = accounts::require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account has a lab dashboard",
        ));
    }
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &id).await?;
    let (balance, equity, initial, positions, orders, unpriced) = {
        let broker = cell.lock().await;
        let (balance, equity, unpriced) = broker
            .balance(&id)
            .map(|reading| (reading.balance, reading.equity, reading.unpriced))
            .unwrap_or_default();
        (
            balance,
            equity,
            broker.initial_balance(),
            broker.positions(&id),
            broker.orders(&id),
            unpriced,
        )
    };

    // The newest 5 000 rows, returned oldest first: a table kept for the life
    // of an account would otherwise freeze the curve at its first days.
    let curve: Vec<EquityRow> = sqlx::query_as(
        "SELECT ts, period, kind, balance, equity FROM (\
           SELECT id, ts, period, kind, balance, equity FROM lab_equity \
           WHERE account_id = ? ORDER BY ts DESC, id DESC LIMIT 5000\
         ) ORDER BY ts, id",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let notes: Vec<Value> = sqlx::query(
        "SELECT id, ts, body FROM lab_journal \
         WHERE account_id = ? AND user_id = ? AND kind = 'note' ORDER BY ts DESC, id DESC",
    )
    .bind(&id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|row| {
        let id: i64 = row.get(0);
        let ts: i64 = row.get(1);
        let body: String = row.get(2);
        json!({ "id": id.to_string(), "ts": ts, "body": body })
    })
    .collect();

    Ok(Json(json!({
        "account": accounts::view(&state, account).await,
        "balance": balance,
        "equity": equity,
        "initialBalance": initial,
        "drawdown": initial - equity,
        "positions": positions,
        // 77.2: the Lab workspace has its own Orders view from the same book.
        "orders": orders,
        "notes": notes,
        "curve": curve,
        // 70.16: a book the mark could not convert, named so the card is not
        // read as fully priced.
        "unpriced": unpriced,
    })))
}

/// `POST /api/accounts/{id}/finish`: the closing note turns an account into a
/// read-only record. Only a flat account can be finished, and it keeps no
/// working order: `paper::tick` fills one without seeing the row's status.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishBody {
    #[serde(default)]
    pub note: String,
}

pub async fn finish(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<FinishBody>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = accounts::require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account can be finished",
        ));
    }
    if account.status == "finished" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_finished",
            "the account is already finished",
        ));
    }
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &id).await?;
    let note = body.note.trim();
    let finished_at = state.clock_now();
    // One critical section: the flat check, the cancelled orders and the
    // `status` write. `place` and `modify` read the row after taking the same
    // lock, so no order can be accepted between the check and the write, and
    // no resting order can be filled after the account is finished.
    let (snapshot, events) = {
        let mut broker = cell.lock().await;
        let open = broker.positions(&id).len();
        if open > 0 {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "open_positions",
                format!("close the {open} open position(s) before finishing"),
            ));
        }
        for order in broker.orders(&id) {
            let _ = broker.cancel(&id, &order.id);
        }
        sqlx::query(
            "UPDATE accounts SET status = 'finished', status_reason = ?, finished_at = ? \
             WHERE id = ? AND user_id = ?",
        )
        .bind(note)
        .bind(finished_at)
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        sqlx::query(
            "INSERT INTO lab_journal (account_id, ts, kind, body, user_id) VALUES (?, ?, 'finish', ?, ?)",
        )
        .bind(&id)
        .bind(finished_at)
        .bind(note)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        (broker.clone(), broker.events())
    };
    store
        .save(&id, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(&state, &id, &snapshot, &events).await;
    accounts::log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.finish",
        &id,
        json!({ "note": note }),
        "ok",
    )
    .await;

    let finished = accounts::require(&state.pool, Some(user_id), &id).await?;
    state.resource_changed(crate::mcp_resources::lab_report_uri(&id));
    Ok(Json(accounts::view(&state, finished).await))
}

/// `POST /api/accounts/{id}/clone`: a new account with the source's settings,
/// its funded amount and an empty history. The goal text is carried only when
/// asked for: a clone is usually the next experiment, not a rerun.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneBody {
    #[serde(default)]
    pub goal: bool,
    /// 52.6: set by the MCP tool that clones on an agent's behalf; not an HTTP
    /// field, for the same reason as `CreateBody::lab_owner`.
    #[serde(skip)]
    pub lab_owner: Option<String>,
}

pub async fn clone(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<CloneBody>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let source = accounts::require(&state.pool, Some(user_id), &id).await?;
    if source.platform != "paper" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account can be cloned",
        ));
    }
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &id).await?;
    let (funded, currency, mode) = {
        let broker = cell.lock().await;
        let account = broker.account();
        (
            broker.initial_balance(),
            account.currency.clone(),
            account.mode,
        )
    };
    let create = CreateBody {
        label: format!("{} (clone)", source.label),
        platform: source.platform,
        mode: source.mode,
        group_name: source.group_name,
        tags: source.tags,
        policy_note: source.policy_note,
        credential: None,
        credential_source: None,
        login: None,
        trading_enabled: source.trading_enabled,
        confirm_live: false,
        starting_balance: Some(funded),
        currency: Some(currency),
        accounting: Some(
            match mode {
                AccountingMode::Hedging => "hedging",
                AccountingMode::Netting => "netting",
            }
            .to_owned(),
        ),
        description: source.description,
        goal: if body.goal {
            source.goal
        } else {
            String::new()
        },
        hypothesis: source.hypothesis,
        leverage: source.leverage,
        cost_model: Some(source.cost_model),
        cost_profile: Some(source.cost_profile),
        limits: Some(source.limits),
        kind: Some(source.kind),
        status: Some("active".to_owned()),
        lab_owner: body.lab_owner,
    };
    let created = accounts::create(State(state.clone()), auth.clone(), Json(create)).await?;
    accounts::log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.clone",
        &created.id,
        json!({ "source": id }),
        "ok",
    )
    .await;
    Ok(created)
}


#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteBody {
    pub body: String,
}

/// `POST /api/accounts/{id}/notes`: add a dated note to a lab account.
pub async fn add_note(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<NoteBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = accounts::require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account has lab notes",
        ));
    }
    let text = body.body.trim();
    if text.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "a note needs a body",
        ));
    }
    let ts = state.clock_now();
    let result = sqlx::query(
        "INSERT INTO lab_journal (account_id, ts, kind, body, user_id) VALUES (?, ?, 'note', ?, ?)",
    )
    .bind(&id)
    .bind(ts)
    .bind(text)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "id": result.last_insert_rowid().to_string(),
        "ts": ts,
        "body": text,
    })))
}

/// `PATCH /api/accounts/{id}/notes/{noteId}`: edit an existing account note.
pub async fn edit_note(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path((id, note_id)): Path<(String, String)>,
    Json(body): Json<NoteBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = accounts::require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account has lab notes",
        ));
    }
    let text = body.body.trim();
    if text.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "a note needs a body",
        ));
    }
    let note_id: i64 = note_id.parse().map_err(|_| {
        ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such note")
    })?;
    let changed = sqlx::query(
        "UPDATE lab_journal SET body = ? \
         WHERE id = ? AND account_id = ? AND user_id = ? AND kind = 'note'",
    )
    .bind(text)
    .bind(note_id)
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .rows_affected();
    if changed == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such note",
        ));
    }
    let ts: i64 = sqlx::query_scalar("SELECT ts FROM lab_journal WHERE id = ?")
        .bind(note_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({ "id": note_id.to_string(), "ts": ts, "body": text })))
}

/// `DELETE /api/accounts/{id}/notes/{noteId}`: remove an account note.
pub async fn delete_note(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path((id, note_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = accounts::require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account has lab notes",
        ));
    }
    let note_id: i64 = note_id.parse().map_err(|_| {
        ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such note")
    })?;
    let changed = sqlx::query(
        "DELETE FROM lab_journal \
         WHERE id = ? AND account_id = ? AND user_id = ? AND kind = 'note'",
    )
    .bind(note_id)
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .rows_affected();
    if changed == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such note",
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}

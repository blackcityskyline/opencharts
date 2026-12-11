//! The lab dashboard's read side (docs/ROADMAP.md → 52.4).
//!
//! The journal endpoints already answer "what did this account trade" and the
//! trading endpoints "what is in the book"; this module is the one page that
//! needs both plus the equity record of 52.2, in one round trip per screen.
//! Everything here is read-only: a lab page cannot place an order.

use axum::{
    extract::{Path, State},
    Json,
};
use oc_core::broker::{BrokerAdapter, Position};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    accounts::{self, AccountView},
    auth::ApiError,
    broker::BrokerStore,
    AppState,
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

/// `GET /api/lab/accounts`: every paper account, one row each.
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<LabRow>>, ApiError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM accounts WHERE platform = 'paper' ORDER BY created_at, id",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let store = BrokerStore::new(state.pool.clone());
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let account = accounts::require(&state.pool, &id).await?;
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
            account: accounts::view(&state, account).await,
            balance,
            equity,
            open_positions: open,
            drawdown: initial - equity,
        });
    }
    Ok(Json(rows))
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
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let account = accounts::require(&state.pool, &id).await?;
    if account.platform != "paper" {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_request",
            "only a paper account has a lab dashboard",
        ));
    }
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &id).await?;
    let (balance, equity, initial, positions): (f64, f64, f64, Vec<Position>) = {
        let broker = cell.lock().await;
        let (balance, equity) = broker
            .balance(&id)
            .map(|reading| (reading.balance, reading.equity))
            .unwrap_or_default();
        (
            balance,
            equity,
            broker.initial_balance(),
            broker.positions(&id),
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

    Ok(Json(json!({
        "account": accounts::view(&state, account).await,
        "balance": balance,
        "equity": equity,
        "initialBalance": initial,
        "drawdown": initial - equity,
        "positions": positions,
        "curve": curve,
    })))
}

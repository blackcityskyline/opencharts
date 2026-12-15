//! The paper lab's account model and its limits (docs/ROADMAP.md → 52.1).
//!
//! The model itself lives in `oc_core::lab` (67.3): limits, trading hours and
//! the check in front of the broker are pure. This file is the row lookup, the
//! API error a breach becomes, and the pause that writes.
//!
//! A total-drawdown breach is the one that changes the account: it is paused,
//! the reason goes to `lab_journal` (and the row's own `status_reason`), and
//! later orders are refused by the status check without touching the broker.

use axum::http::StatusCode;
use oc_core::broker::{OrderIntent, PaperBroker};
use sqlx::SqlitePool;

use crate::{accounts::StoredAccount, auth::ApiError, now_seconds};

pub use oc_core::broker::{CostModel, PIP};
pub use oc_core::lab::{Breach, Limits, TradingHours, KINDS, STATUSES};

fn view(account: &StoredAccount) -> oc_core::lab::LabAccount<'_> {
    oc_core::lab::LabAccount {
        id: &account.id,
        status: &account.status,
        status_reason: &account.status_reason,
        limits: &account.limits,
    }
}

/// The HTTP error a breach becomes.
pub fn api(breach: &Breach) -> ApiError {
    ApiError::new(
        if breach.code == "account_paused" {
            StatusCode::CONFLICT
        } else {
            StatusCode::BAD_REQUEST
        },
        breach.code,
        breach.reason(),
    )
}

/// The lab row of one account, parsed. `None` is not an error: a non-paper
/// account has the default (empty) limits and is never refused here.
pub async fn account(
    pool: &SqlitePool,
    user_id: Option<i64>,
    id: &str,
) -> Result<StoredAccount, ApiError> {
    crate::accounts::require(pool, user_id, id).await
}

/// The account's lifecycle on its own: every order path needs it, including a
/// modify of an existing order.
pub fn status(account: &StoredAccount) -> Result<(), Breach> {
    oc_core::lab::status(&view(account))
}

/// What this order asks for, against the account's limits.
pub fn check_intent(
    account: &StoredAccount,
    symbol: &str,
    lots: f64,
    now: i64,
) -> Result<(), Breach> {
    oc_core::lab::check_intent(&view(account), symbol, lots, now)
}

/// The whole check, in front of the broker: status, the order, the state.
pub fn check(
    account: &StoredAccount,
    broker: &PaperBroker,
    intent: &OrderIntent,
    now: i64,
) -> Result<(), Breach> {
    oc_core::lab::check(&view(account), broker, intent, now)
}

/// Pause the account and keep the reason: the row is what a card reads, the
/// journal row is what the 52.5 report keeps once the row moves on.
pub async fn pause(pool: &SqlitePool, id: &str, breach: &Breach) -> Result<(), ApiError> {
    let reason = breach.reason();
    sqlx::query("UPDATE accounts SET status = 'paused', status_reason = ? WHERE id = ?")
        .bind(&reason)
        .bind(id)
        .execute(pool)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("INSERT INTO lab_journal (account_id, ts, kind, body) VALUES (?, ?, 'pause', ?)")
        .bind(id)
        .bind(now_seconds())
        .bind(&reason)
        .execute(pool)
        .await
        .map_err(ApiError::internal)?;
    tracing::warn!(account = %id, reason = %reason, "lab account paused by its drawdown limit");
    Ok(())
}

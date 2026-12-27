//! Reconciliation (docs/ROADMAP.md → 57.2): what the venue holds against what
//! the ledger holds.
//!
//! The terminal writes its ledger from events it saw. A position opened or
//! closed by hand at the venue never passes through that path, and a ledger row
//! can outlive the position it describes. This module compares the two sides,
//! keeps every difference until it is resolved by an explicit choice, and
//! lists working orders that have been open too long.
//!
//! A difference is not repaired silently. `adopt` takes the venue's side (a
//! manual position becomes a ledger trade, never a duplicate), `ignore` keeps
//! the ledger, `cancel` drops a stuck order. Everything else waits.
//!
//! The broker side is read from the accounts the trading routes serve: the
//! paper brokers and, since 72.1, the venue adapters the routes hold open
//! (cTrader first). An account whose adapter cannot be opened has no readable
//! snapshot, so it is skipped rather than guessed at.

use std::collections::HashSet;

use axum::{
    extract::{Path, State as AxumState},
    http::HeaderMap,
    response::Json,
    Extension,
};
use oc_core::broker::{
    BrokerAdapter, BrokerEvent, Order, OrderStatus, Position, Side, UnknownResolution,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::{
    auth::{ApiError, AuthInfo},
    now_seconds, AppState,
};

/// The kinds a difference can have. The string is the API's own vocabulary.
pub const POSITION_NOT_IN_LEDGER: &str = "position_not_in_ledger";
pub const LEDGER_NOT_AT_BROKER: &str = "ledger_not_at_broker";
pub const STUCK_ORDER: &str = "stuck_order";
/// 72.2: a `place` whose answer never came. Resolved by client order id.
pub const UNKNOWN_ORDER: &str = "unknown_order";

/// How long a working order may sit before it is listed. `OCD_STUCK_ORDER_SECS`.
const STUCK_ORDER_DEFAULT: i64 = 60 * 60;

/// How often the scan runs. `OCD_RECONCILE_SECS`; 0 turns it off.
const SCAN_EVERY_DEFAULT: u64 = 15 * 60;

/// One open trade of the ledger, as the comparison needs it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LedgerTrade {
    pub id: String,
    pub external_ref: Option<String>,
    pub symbol: String,
    pub side: String,
    pub lots_total: f64,
    pub entry_avg: f64,
    pub opened_at: i64,
}

/// One disagreement, before it is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub kind: &'static str,
    /// The position id at the venue, or the trade id in the ledger.
    pub subject: String,
    pub symbol: String,
    pub side: String,
    pub lots: f64,
    pub entry: Option<f64>,
    pub opened_at: i64,
    pub detail: String,
}

/// The comparison itself: pure, so every case is a unit test.
///
/// A trade with no `external_ref` is a manual one; the venue knows nothing
/// about it and it is never reported.
pub fn diff(
    positions: &[Position],
    orders: &[Order],
    ledger: &[LedgerTrade],
    now: i64,
    stuck_after: i64,
) -> Vec<Difference> {
    let held: HashSet<&str> = positions.iter().map(|row| row.id.as_str()).collect();
    let known: HashSet<&str> = ledger
        .iter()
        .filter_map(|trade| trade.external_ref.as_deref())
        .collect();
    let mut diffs: Vec<Difference> = Vec::new();
    for position in positions {
        if known.contains(position.id.as_str()) {
            continue;
        }
        diffs.push(Difference {
            kind: POSITION_NOT_IN_LEDGER,
            subject: position.id.clone(),
            symbol: position.symbol.clone(),
            side: side_text(position.side).to_owned(),
            lots: position.lots,
            entry: Some(position.entry),
            opened_at: position.opened_at,
            detail: format!(
                "the venue holds {} lots of {}, the ledger has no trade for it",
                position.lots, position.symbol
            ),
        });
    }
    for trade in ledger {
        let Some(reference) = trade.external_ref.as_deref() else {
            continue;
        };
        if held.contains(reference) {
            continue;
        }
        diffs.push(Difference {
            kind: LEDGER_NOT_AT_BROKER,
            subject: trade.id.clone(),
            symbol: trade.symbol.clone(),
            side: trade.side.clone(),
            lots: trade.lots_total,
            entry: Some(trade.entry_avg),
            opened_at: trade.opened_at,
            detail: format!(
                "the ledger holds {} {} but the venue has no position {reference}",
                trade.lots_total, trade.symbol
            ),
        });
    }
    for order in orders {
        if order.status == OrderStatus::Unknown {
            let key = if order.idempotency_key.is_empty() {
                order.id.clone()
            } else {
                order.idempotency_key.clone()
            };
            diffs.push(Difference {
                kind: UNKNOWN_ORDER,
                subject: key.clone(),
                symbol: order.symbol.clone(),
                side: side_text(order.side).to_owned(),
                lots: order.lots,
                entry: order.price,
                opened_at: order.created_at,
                detail: format!(
                    "the {} order for {} lots of {} has an unknown outcome; client id {}",
                    side_text(order.side),
                    order.lots,
                    order.symbol,
                    key
                ),
            });
            continue;
        }
        if order.status != OrderStatus::Working || order.created_at <= 0 {
            continue;
        }
        if now - order.created_at < stuck_after {
            continue;
        }
        diffs.push(Difference {
            kind: STUCK_ORDER,
            subject: order.id.clone(),
            symbol: order.symbol.clone(),
            side: side_text(order.side).to_owned(),
            lots: order.lots,
            entry: order.price,
            opened_at: order.created_at,
            detail: format!(
                "a working {} order for {} lots of {} has been open for {} minutes",
                side_text(order.side),
                order.lots,
                order.symbol,
                (now - order.created_at) / 60
            ),
        });
    }
    diffs.sort_by(|left, right| (left.kind, &left.subject).cmp(&(right.kind, &right.subject)));
    diffs
}

fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn stuck_after() -> i64 {
    std::env::var("OCD_STUCK_ORDER_SECS")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(STUCK_ORDER_DEFAULT)
        .max(1)
}

async fn platform_of(pool: &SqlitePool, account: &str) -> Result<String, ApiError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT platform FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(pool)
        .await
        .map_err(ApiError::internal)?;
    row.map(|(platform,)| platform).ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::NOT_FOUND,
            "not_found",
            "no such account",
        )
    })
}

/// Compare every account the trading routes serve and store what disagrees.
/// Returns the number of open differences.
pub async fn scan(state: &AppState) -> Result<usize, ApiError> {
    let store = crate::broker::BrokerStore::new(state.pool.clone());
    let accounts: Vec<(String, String)> =
        sqlx::query_as("SELECT id, platform FROM accounts ORDER BY id")
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let stuck_after = stuck_after();
    let mut open = 0;
    for (account, platform) in accounts {
        let (positions, orders) = if platform == "paper" {
            let cell = match state.paper().broker(&store, &account).await {
                Ok(cell) => cell,
                // An account that holds no broker is not a difference; anything
                // else is a real failure and says so.
                Err(error) if error.parts().2 == axum::http::StatusCode::NOT_FOUND => continue,
                Err(error) => {
                    tracing::warn!(?error, account = %account, "57.2: no readable broker");
                    continue;
                }
            };
            let broker = cell.lock().await;
            (broker.positions(&account), broker.orders(&account))
        } else {
            let entry = match crate::trading_api::ensure_adapter(state, &account).await {
                Ok(entry) => entry,
                Err(error) => {
                    // AdapterDesk already logged the open failure once; do not
                    // repeat the same warning on every scan tick.
                    if error.parts().0 != "adapter_unavailable" {
                        tracing::warn!(?error, account = %account, "57.2: no readable adapter");
                    }
                    continue;
                }
            };
            // 72.2: refresh the adapter before comparing. A failed refresh
            // leaves this account's existing rows, including unresolved unknown
            // orders, untouched; deleting them on a stale snapshot would hide
            // an order that may still be live.
            match crate::trading_api::adapter_call(&entry, |entry| {
                let venue = entry.venue_account.clone();
                entry.adapter.sync(&venue)?;
                // 70.27 (3): sync may queue Filled/Closed events from the
                // deals after its cursor; drain them so the journal sees a
                // closure found during reconciliation.
                let events = entry.adapter.events();
                let balance = entry.adapter.balance(&venue);
                Ok::<_, oc_core::broker::BrokerError>((
                    entry.adapter.positions(&venue),
                    entry.adapter.orders(&venue),
                    events,
                    balance,
                ))
            })
            .await
            {
                Ok(Ok((positions, orders, events, balance))) => {
                    if !events.is_empty() {
                        crate::trading_api::deliver_adapter(
                            state, &account, &entry, &events, balance,
                        )
                        .await;
                    }
                    (positions, orders)
                }
                Ok(Err(error)) => {
                    tracing::warn!(?error, account = %account, "57.2: adapter refresh failed");
                    continue;
                }
                Err(error) => {
                    tracing::warn!(?error, account = %account, "57.2: no readable adapter");
                    continue;
                }
            }
        };
        let ledger: Vec<LedgerTrade> = sqlx::query_as(
            // `entry_avg` is stored in ticks: the comparison is in prices. A
            // trade with no fill yet is not the ledger holding the position,
            // so an interrupted adopt is repaired by the next one.
            "SELECT id, external_ref, symbol, side, lots_total * 1.0 AS lots_total, \
             entry_avg * CAST(tick_size AS REAL) AS entry_avg, opened_at \
             FROM trades WHERE account_id = ? AND status = 'open' AND source IN ('broker', 'paper') \
             AND lots_total > 0",
        )
        .bind(&account)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        let diffs = diff(&positions, &orders, &ledger, now_seconds(), stuck_after);
        open += record(&state.pool, &account, &diffs).await?;
    }
    Ok(open)
}

/// Store this scan's differences, keep the resolved ones, drop the ones that
/// no longer apply.
async fn record(pool: &SqlitePool, account: &str, diffs: &[Difference]) -> Result<usize, ApiError> {
    let existing: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT id, kind, subject FROM reconciliations \
         WHERE account_id = ? AND choice IS NULL",
    )
    .bind(account)
    .fetch_all(pool)
    .await
    .map_err(ApiError::internal)?;
    let keep: HashSet<(&str, &str)> = diffs
        .iter()
        .map(|row| (row.kind, row.subject.as_str()))
        .collect();
    for (id, kind, subject) in existing {
        if keep.contains(&(kind.as_str(), subject.as_str())) {
            continue;
        }
        sqlx::query("DELETE FROM reconciliations WHERE id = ? AND choice IS NULL")
            .bind(&id)
            .execute(pool)
            .await
            .map_err(ApiError::internal)?;
    }
    for row in diffs {
        sqlx::query(
            "INSERT INTO reconciliations (id, account_id, kind, subject, symbol, side, lots, \
             entry, opened_at, detail, seen_at) \
             VALUES (lower(hex(randomblob(16))), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(account_id, kind, subject) DO UPDATE SET \
             symbol = excluded.symbol, side = excluded.side, lots = excluded.lots, \
             entry = excluded.entry, opened_at = excluded.opened_at, \
             detail = excluded.detail, seen_at = excluded.seen_at \
             WHERE reconciliations.choice IS NULL",
        )
        .bind(account)
        .bind(row.kind)
        .bind(&row.subject)
        .bind(&row.symbol)
        .bind(&row.side)
        .bind(row.lots)
        .bind(row.entry)
        .bind(row.opened_at)
        .bind(&row.detail)
        .bind(now_seconds())
        .execute(pool)
        .await
        .map_err(ApiError::internal)?;
    }
    let open: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM reconciliations WHERE account_id = ? AND choice IS NULL",
    )
    .bind(account)
    .fetch_one(pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(open.0 as usize)
}

/// The scan timer: once at start, then every `OCD_RECONCILE_SECS`.
pub fn spawn(state: AppState) {
    let every = std::env::var("OCD_RECONCILE_SECS")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(SCAN_EVERY_DEFAULT);
    if every == 0 {
        return;
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(every));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            match scan(&state).await {
                Ok(0) => {}
                Ok(open) => tracing::info!(open, "57.2: the ledger and the venue disagree"),
                Err(error) => tracing::warn!(?error, "57.2: the scan failed"),
            }
        }
    });
}

async fn authorized(
    state: &AppState,
    auth: &Option<Extension<AuthInfo>>,
    headers: &HeaderMap,
) -> Result<String, ApiError> {
    let info = auth.as_ref().map(|Extension(info)| info);
    crate::trading_api::authorize(state, info, headers, None).await?;
    crate::trading_api::header_account(headers)
}

/// `GET /api/trading/reconciliation`: the differences that still need a
/// choice.
pub async fn list(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let account = authorized(&state, &auth, &headers).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, subject, symbol, side, lots, entry, opened_at, detail, seen_at \
         FROM reconciliations WHERE account_id = ? AND choice IS NULL \
         ORDER BY kind, subject",
    )
    .bind(&account)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let differences: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id,
                "kind": row.kind,
                "subject": row.subject,
                "symbol": row.symbol,
                "side": row.side,
                "lots": row.lots,
                "entry": row.entry,
                "openedAt": row.opened_at,
                "detail": row.detail,
                "seenAt": row.seen_at,
            })
        })
        .collect();
    Ok(Json(json!({ "differences": differences })))
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    kind: String,
    subject: String,
    symbol: String,
    side: String,
    lots: f64,
    entry: Option<f64>,
    opened_at: i64,
    detail: String,
    seen_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBody {
    /// `adopt` the venue's side, `ignore` it, or `cancel` a stuck order.
    pub choice: String,
}

/// `POST /api/trading/reconciliation/{id} {choice}`: resolve one difference.
pub async fn resolve(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ResolveBody>,
) -> Result<Json<Value>, ApiError> {
    let account = authorized(&state, &auth, &headers).await?;
    // Authorise the agent before revealing whether the difference exists.
    crate::trading_api::agent_api_gate(&state, auth.as_ref().map(|Extension(info)| info), &account)
        .await?;
    match resolve_inner(&state, &auth, &account, id, body).await {
        Ok(value) => Ok(value),
        Err(error) => {
            let (_, _, _) = error.parts();
            crate::trading_api::log(
                &state,
                auth.as_ref().map(|Extension(info)| info),
                "reconciliation.resolve",
                &account,
                json!({ "result": "refused" }),
                "refused",
            )
            .await;
            Err(error)
        }
    }
}

async fn resolve_inner(
    state: &AppState,
    auth: &Option<Extension<AuthInfo>>,
    account: &str,
    id: String,
    body: ResolveBody,
) -> Result<Json<Value>, ApiError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, kind, subject, symbol, side, lots, entry, opened_at, detail, seen_at \
         FROM reconciliations WHERE id = ? AND account_id = ? AND choice IS NULL",
    )
    .bind(&id)
    .bind(account)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let row = row.ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::NOT_FOUND,
            "not_found",
            "no such open difference",
        )
    })?;
    if let Some(Extension(info)) = auth.as_ref() {
        if info.token_id().is_some() {
            crate::trading_api::token_caps(state, Some(info), account, &row.symbol, 0.0).await?;
        }
    }
    let choice = body.choice.trim().to_ascii_lowercase();
    if choice == "ignore" && row.kind == UNKNOWN_ORDER {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_choice",
            "an unknown order must be adopted or closed as not delivered",
        ));
    }
    match choice.as_str() {
        "ignore" => {}
        "adopt" if row.kind == POSITION_NOT_IN_LEDGER => adopt(state, account, &row).await?,
        "adopt" if row.kind == UNKNOWN_ORDER => {
            resolve_unknown(state, account, &row, UnknownResolution::Adopted).await?
        }
        "not_delivered" if row.kind == UNKNOWN_ORDER => {
            resolve_unknown(state, account, &row, UnknownResolution::NotDelivered).await?
        }
        "cancel" if row.kind == STUCK_ORDER => {
            if platform_of(&state.pool, account).await? == "paper" {
                let store = crate::broker::BrokerStore::new(state.pool.clone());
                let cell = state.paper().broker(&store, account).await?;
                // The same bookkeeping the cancel route does: the broker's state
                // is saved and its events join the journal.
                let (result, events, snapshot) = {
                    let mut broker = cell.lock().await;
                    let result = broker.cancel(account, &row.subject);
                    (result, broker.events(), broker.clone())
                };
                result.map_err(crate::trading_api::broker_error)?;
                store
                    .save(account, &snapshot)
                    .await
                    .map_err(ApiError::internal)?;
                crate::paper::deliver(state, account, &snapshot, &events).await;
            } else {
                let entry = crate::trading_api::ensure_adapter(state, account).await?;
                let subject = row.subject.clone();
                let (result, events, balance) =
                    crate::trading_api::adapter_call(&entry, move |entry| {
                        let venue = entry.venue_account.clone();
                        let result = entry.adapter.cancel(&venue, &subject);
                        let events = entry.adapter.events();
                        let balance = entry.adapter.balance(&venue);
                        (result, events, balance)
                    })
                    .await?;
                crate::trading_api::deliver_adapter(state, account, &entry, &events, balance).await;
                result.map_err(crate::trading_api::broker_error)?;
            }
        }
        "adopt" | "cancel" | "not_delivered" => {
            return Err(ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "bad_choice",
                format!("`{choice}` does not apply to a `{}` difference", row.kind),
            ))
        }
        other => {
            return Err(ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "bad_choice",
                format!("`{other}` is not a choice"),
            ))
        }
    }
    sqlx::query(
        "UPDATE reconciliations SET choice = ?, chosen_at = ? \
         WHERE id = ? AND account_id = ? AND choice IS NULL",
    )
    .bind(&choice)
    .bind(now_seconds())
    .bind(&id)
    .bind(account)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    crate::trading_api::log(
        state,
        auth.as_ref().map(|Extension(info)| info),
        "reconciliation.resolve",
        account,
        json!({ "choice": choice, "kind": row.kind, "subject": row.subject }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true, "choice": choice })))
}

/// 72.2: settle an unknown order by its client order id through the account's
/// adapter; the paper broker and a venue adapter both own the resolution.
async fn resolve_unknown(
    state: &AppState,
    account: &str,
    row: &Row,
    resolution: UnknownResolution,
) -> Result<(), ApiError> {
    if platform_of(&state.pool, account).await? == "paper" {
        let store = crate::broker::BrokerStore::new(state.pool.clone());
        let cell = state.paper().broker(&store, account).await?;
        let (result, events, snapshot) = {
            let mut broker = cell.lock().await;
            let result = broker.resolve_unknown(account, &row.subject, resolution);
            (result, broker.events(), broker.clone())
        };
        result.map_err(crate::trading_api::broker_error)?;
        store
            .save(account, &snapshot)
            .await
            .map_err(ApiError::internal)?;
        crate::paper::deliver(state, account, &snapshot, &events).await;
        return Ok(());
    }
    let entry = crate::trading_api::ensure_adapter(state, account).await?;
    let subject = row.subject.clone();
    let (result, events, balance) = crate::trading_api::adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let result = entry.adapter.resolve_unknown(&venue, &subject, resolution);
        let events = entry.adapter.events();
        let balance = entry.adapter.balance(&venue);
        (result, events, balance)
    })
    .await?;
    crate::trading_api::deliver_adapter(state, account, &entry, &events, balance).await;
    result.map_err(crate::trading_api::broker_error)
}

/// Take the venue's side: a position that the ledger lost becomes a trade,
/// journaled from a fill at the position's own entry, never a duplicate.
async fn adopt(state: &AppState, account: &str, row: &Row) -> Result<(), ApiError> {
    let platform = platform_of(&state.pool, account).await?;
    let (position, synthetic_spec) = if platform == "paper" {
        let store = crate::broker::BrokerStore::new(state.pool.clone());
        let cell = state.paper().broker(&store, account).await?;
        let broker = cell.lock().await;
        (
            broker
                .positions(account)
                .into_iter()
                .find(|position| position.id == row.subject),
            None,
        )
    } else {
        let entry = crate::trading_api::ensure_adapter(state, account).await?;
        let subject = row.subject.clone();
        let (position, specs) = crate::trading_api::adapter_call(&entry, move |entry| {
            let venue = entry.venue_account.clone();
            let position = entry
                .adapter
                .positions(&venue)
                .into_iter()
                .find(|position| position.id == subject);
            (position, entry.specs.clone())
        })
        .await?;
        let spec = position
            .as_ref()
            .and_then(|position| specs.get(&position.symbol).copied());
        (position, spec)
    };
    let position = position.ok_or_else(|| {
        ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "gone",
            "the venue no longer holds this position",
        )
    })?;
    let mut journal = crate::journal::JournalService::new(state.pool.clone());
    // Without the contract spec the trade cannot be valued, so this is a
    // refusal with a reason, not a 500 on a button that never succeeds.
    let spec = synthetic_spec.or_else(|| crate::paper::symbol_spec(state, &position.symbol));
    let Some(spec) = spec else {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "no_symbol_spec",
            format!("no contract spec for {}", position.symbol),
        ));
    };
    journal.set_spec(&position.symbol, spec);
    let written = journal
        .ingest_events(
            account,
            &[BrokerEvent::Filled {
                order_id: format!("adopted-{}", position.id),
                position_id: Some(position.id.clone()),
                symbol: position.symbol.clone(),
                side: position.side,
                price: position.entry,
                lots: position.lots,
                commission: 0.0,
                swap: 0.0,
                costs_unknown: true,
                entry_time_unknown: false,
                ts: position.opened_at.max(1),
            }],
        )
        .await
        .map_err(ApiError::internal)?;
    // A ledger trade the journal already holds would be named resolved while
    // the two sides still disagree: that is not an adoption.
    if written == 0 {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "nothing_to_adopt",
            "the ledger already has this position; resolve it by hand",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(id: &str, lots: f64) -> Position {
        Position {
            id: id.to_owned(),
            symbol: "EURUSD".to_owned(),
            side: Side::Buy,
            lots,
            entry: 1.1,
            stop: None,
            take: None,
            opened_at: 1_000,
        }
    }

    fn order(id: &str, created_at: i64) -> Order {
        Order {
            id: id.to_owned(),
            symbol: "EURUSD".to_owned(),
            side: Side::Sell,
            kind: oc_core::broker::OrderType::Limit,
            lots: 0.2,
            price: Some(1.2),
            stop: None,
            take: None,
            status: OrderStatus::Working,
            created_at,
            filled_at: None,
            idempotency_key: String::new(),
        }
    }

    fn trade(id: &str, reference: Option<&str>) -> LedgerTrade {
        LedgerTrade {
            id: id.to_owned(),
            external_ref: reference.map(str::to_owned),
            symbol: "EURUSD".to_owned(),
            side: "buy".to_owned(),
            lots_total: 0.1,
            entry_avg: 1.1,
            opened_at: 1_000,
        }
    }

    /// 57.2: a position nobody journaled and a trade the venue does not hold.
    #[test]
    fn the_two_sides_are_compared_by_position_id() {
        let diffs = diff(
            &[position("9001", 0.5), position("9002", 0.1)],
            &[],
            &[trade("t1", Some("9001")), trade("t2", Some("9003"))],
            2_000,
            i64::MAX,
        );
        assert_eq!(diffs.len(), 2, "{diffs:?}");
        // Sorted by kind, so the ledger's side comes first.
        assert_eq!(diffs[0].kind, LEDGER_NOT_AT_BROKER);
        assert_eq!(diffs[0].subject, "t2");
        assert_eq!(diffs[0].symbol, "EURUSD");
        assert_eq!(diffs[0].lots, 0.1);
        assert_eq!(diffs[1].kind, POSITION_NOT_IN_LEDGER);
        assert_eq!(diffs[1].subject, "9002");
        assert_eq!(diffs[1].entry, Some(1.1));
        assert!(diffs[1].detail.contains("0.1 lots"), "{}", diffs[1].detail);
    }

    /// A manual trade has no venue reference: it is never reported.
    #[test]
    fn a_manual_trade_is_not_a_difference() {
        let diffs = diff(&[], &[], &[trade("manual", None)], 2_000, i64::MAX);
        assert!(diffs.is_empty(), "{diffs:?}");
    }

    /// Only a working order that has been open past the limit is stuck; a
    /// filled one is not, and an unknown creation time is not.
    #[test]
    fn only_a_long_working_order_is_stuck() {
        let mut filled = order("7002", 1_000);
        filled.status = OrderStatus::Filled;
        let diffs = diff(
            &[],
            &[order("7001", 1_000), filled, order("7003", 0)],
            &[],
            1_000 + 3_600,
            3_600,
        );
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert_eq!(diffs[0].kind, STUCK_ORDER);
        assert_eq!(diffs[0].subject, "7001");
        assert!(
            diffs[0].detail.contains("60 minutes"),
            "{}",
            diffs[0].detail
        );
        // One second short of the limit is not stuck yet.
        assert!(diff(&[], &[order("7001", 1_000)], &[], 1_000 + 3_599, 3_600).is_empty());
    }
}

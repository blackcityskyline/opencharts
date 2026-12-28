//! Agent trading: modes, caps and drafts (docs/ROADMAP.md → 51.6).
//!
//! Off by default: a token/account pair has no row, or `mode = 'none'`. The
//! mode decides what an agent may do — `propose` only writes a draft,
//! `confirm` lets a human execute it, `auto` executes at once — and the caps
//! apply on top of every mode. A `trade` scope is necessary too; neither one
//! grants the other.
//!
//! A draft is a row, so it survives a restart and expires by its own
//! `expires_at` (15 minutes). Execution marks the draft `executed` *before*
//! the broker call in one conditional `UPDATE`: two confirmations of the same
//! draft cannot place two orders. Every attempt is already audited by the MCP
//! layer as `mcp.call` with the agent id.

use serde_json::{json, Value};

use axum::http::StatusCode;

use oc_core::broker::BrokerAdapter;

use crate::{api_tokens::TokenRow, auth::ApiError, trading_api::PlaceBody, AppState};

// The mode ladder and the caps are `oc_core::agent` (67.3); these names are
// re-exported so the routes, `api_tokens` and the tests keep their path.
// `Policy` stays crate-visible, as it was before the move.
pub(crate) use oc_core::agent::Policy;
pub use oc_core::agent::{DRAFT_SECONDS, MODES};

/// The `agent_modes` row, in the order `policy` reads it.
type PolicyRow = (
    String,
    Option<f64>,
    Option<f64>,
    String,
    Option<f64>,
    Option<i64>,
    i64,
);

/// The `order_drafts` row `confirm` reads.
type DraftRow = (
    String,
    String,
    String,
    String,
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    i64,
    String,
    String,
    Option<String>,
);

const MODE_COLUMNS: &str = "mode, max_lots_per_order, max_open_lots, symbols, \
     max_loss_per_day, max_orders_per_hour, ui_money";

/// Serialises an agent's caps-check with the placement it authorises, so two
/// parallel calls cannot both fit the last open-lot slot. `ponytail:` one
/// global lock; per-account locks if a farm of agents ever needs the throughput.
pub(crate) static ORDERS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 64.3: one-day idempotency ledger for accepted money calls.
const ACCEPT_SECONDS: i64 = 86_400;

fn fingerprint(value: &Value) -> String {
    oc_core::experiments::sha256_hex(value.to_string().as_bytes())
}

fn execute_fingerprint(account: &str, body: &PlaceBody) -> String {
    fingerprint(&json!({
        "tool": "order_execute",
        "account": account,
        "symbol": body.symbol,
        "side": serde_json::to_value(body.side).ok(),
        "kind": serde_json::to_value(body.kind).ok(),
        "lots": body.lots,
        "price": body.price,
        "stop": body.stop,
        "take": body.take,
        "plan": body.plan,
    }))
}

fn confirm_fingerprint(id: &str) -> String {
    fingerprint(&json!({ "tool": "order_confirm", "id": id }))
}

fn accepted(value_id: &str) -> Value {
    json!({ "accepted": true, "status": "accepted", "id": value_id })
}

/// The broker key is namespaced by user, token and UTC day so two agents
/// choosing the same key never collide, and an expired key can be reused after
/// a day without hitting the broker's own idempotency table.
fn scoped_broker_key(state: &AppState, token: &TokenRow, key: &str) -> String {
    let day = state.clock_now().div_euclid(ACCEPT_SECONDS);
    let digest = oc_core::experiments::sha256_hex(
        format!("{}:{}:{}", token.user_id.unwrap_or(0), token.id, key).as_bytes(),
    );
    format!("ag:{}:{day}", &digest[..24])
}

async fn remembered_answer(
    state: &AppState,
    token: &TokenRow,
    key: &str,
    request_fingerprint: &str,
) -> Result<Option<Value>, ApiError> {
    let now = state.clock_now();
    sqlx::query("DELETE FROM agent_acceptances WHERE expires_at <= ?")
        .bind(now)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let stored: Option<(String, String)> = sqlx::query_as(
        "SELECT request_fingerprint, response_json FROM agent_acceptances          WHERE user_id = ? AND token_id = ? AND idempotency_key = ?",
    )
    .bind(token.user_id.unwrap_or(0))
    .bind(&token.id)
    .bind(key)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    match stored {
        None => Ok(None),
        Some((stored, _text)) if stored != request_fingerprint => Err(ApiError::new(
            StatusCode::CONFLICT,
            "idempotency_mismatch",
            "this idempotency key belongs to a different request",
        )),
        Some((_, text)) => Ok(serde_json::from_str(&text).ok()),
    }
}

async fn remember_answer(
    state: &AppState,
    token: &TokenRow,
    key: &str,
    request_fingerprint: &str,
    answer: &Value,
) -> Result<(), ApiError> {
    let now = state.clock_now();
    sqlx::query(
        "INSERT OR REPLACE INTO agent_acceptances          (user_id, token_id, idempotency_key, request_fingerprint, response_json, expires_at)          VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(token.user_id.unwrap_or(0))
    .bind(&token.id)
    .bind(key)
    .bind(request_fingerprint)
    .bind(answer.to_string())
    .bind(now + ACCEPT_SECONDS)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

/// The row for this token and account, or the default `none` policy.
pub(crate) async fn policy(
    state: &AppState,
    token: &TokenRow,
    account: &str,
) -> Result<Policy, ApiError> {
    let row: Option<PolicyRow> = sqlx::query_as(&format!(
        "SELECT {MODE_COLUMNS} FROM agent_modes WHERE token_id = ? AND account_id = ?"
    ))
    .bind(&token.id)
    .bind(account)
    .fetch_optional(state.reader())
    .await
    .map_err(ApiError::internal)?;
    Ok(match row {
        None => Policy::default(),
        Some((mode, lots, open, symbols, loss, orders, ui_money)) => Policy {
            mode,
            max_lots_per_order: lots,
            max_open_lots: open,
            // A corrupted column must not read as "any symbol" (empty).
            symbols: serde_json::from_str(&symbols).unwrap_or_else(|_| vec!["\u{0}".to_owned()]),
            max_loss_per_day: loss,
            max_orders_per_hour: orders,
            ui_money: ui_money != 0,
        },
    })
}

fn refuse(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, message)
}

fn bad_request(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

pub(crate) fn human_confirmation_required() -> ApiError {
    refuse(
        "human_confirmation_required",
        "confirming past an unknown order requires a human owner",
    )
}

/// Refuse with the reason the caller can act on: its own mode, a cap, the
/// kill switch, or a live account that may not run alone.
pub(crate) async fn guard(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    policy: &Policy,
    needed: &str,
    body: &PlaceBody,
) -> Result<(), ApiError> {
    if !policy.allows(needed) {
        return Err(refuse(
            "agent_mode",
            format!(
                "the agent's mode on this account is {:?}; this call needs {:?}",
                policy.mode(),
                needed
            ),
        ));
    }
    guard_caps(
        state,
        token,
        account,
        policy,
        needed,
        body.symbol.trim(),
        body.lots,
    )
    .await
}

/// The caps of every mode, plus the kill switch and the account's own state.
/// `needed = "owner"` skips the simulated-account rule: a human may confirm a
/// live draft once the PIN has unlocked trading.
pub(crate) async fn guard_caps(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    policy: &Policy,
    needed: &str,
    symbol: &str,
    lots: f64,
) -> Result<(), ApiError> {
    if crate::trading::kill_switch(state, token.user_id).await? {
        return Err(refuse(
            "kill_switch",
            "the kill switch is on; no agent trades",
        ));
    }
    let row: Option<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT trading_enabled, platform, secret_id FROM accounts WHERE id = ?")
            .bind(account)
            .fetch_optional(state.reader())
            .await
            .map_err(ApiError::internal)?;
    let Some((enabled, platform, secret_id)) = row else {
        return Err(refuse(
            "account_disabled",
            "trading is disabled for this account",
        ));
    };
    if enabled != 1 {
        return Err(refuse(
            "account_disabled",
            "trading is disabled for this account",
        ));
    }
    // 51.6: only a simulated account (paper, lab, or a demo adapter) may run
    // `auto`; the rule comes from the adapter, not from the account label.
    if needed == "auto"
        && !crate::trading_api::auto_simulated(state, &platform, account, secret_id.as_deref())
            .await?
    {
        return Err(refuse(
            "auto_not_simulated",
            "only a simulated (paper, lab or demo) account may trade in `auto` mode",
        ));
    }
    // 51.9: a browser command may have no symbol of its own; the order path
    // always sends one, so an empty symbol only skips the list here.
    let symbol = oc_core::costs::canonical_symbol(symbol);
    if let Some(reason) = policy.symbol_breach(&symbol) {
        return Err(refuse("symbol_not_allowed", reason));
    }
    if let Some(reason) = policy.lots_breach(lots) {
        return Err(refuse("max_lots", reason));
    }
    if let Some(cap) = policy.max_open_lots {
        // 51.7/72.1: a venue adapter's working orders live outside the paper
        // broker, so this path cannot measure its exposure. Refuse execution in
        // every mode rather than read 0 and let an agent or owner stack past
        // the cap. `propose` only writes a draft, so it can still be written;
        // confirming or executing it is refused below.
        if !crate::trading_api::simulated(state, &platform, account, secret_id.as_deref()).await? {
            if needed != "propose" {
                return Err(refuse(
                    "max_open_lots",
                    format!(
                        "the agent's cap is {cap} lots open and a venue adapter's exposure cannot be measured here"
                    ),
                ));
            }
        } else {
            let open = open_lots(state, account).await?;
            if let Some(reason) = policy.open_lots_breach(open, lots) {
                return Err(refuse("max_open_lots", reason));
            }
        }
    }
    if policy.max_orders_per_hour.is_some() {
        // Admission: one conditional UPDATE takes a slot only if the hour has
        // one left, so two parallel calls cannot both take the last slot. The
        // slot is spent on the attempt, like 51.5's quota; a failed broker call
        // still used the hour.
        let hour = state.clock_now() - state.clock_now().rem_euclid(3_600);
        let taken = sqlx::query(
            "UPDATE agent_modes SET \
               orders_hour_count = CASE WHEN orders_hour_start = ? THEN orders_hour_count + 1 ELSE 1 END, \
               orders_hour_start = ? \
             WHERE token_id = ? AND account_id = ? AND max_orders_per_hour IS NOT NULL \
               AND (orders_hour_start IS NOT ? OR orders_hour_count < max_orders_per_hour)",
        )
        .bind(hour)
        .bind(hour)
        .bind(&token.id)
        .bind(account)
        .bind(hour)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if taken.rows_affected() == 0 {
            let cap = policy.max_orders_per_hour.unwrap_or_default();
            return Err(refuse(
                "hourly_orders",
                format!("the agent's cap is {cap} orders per hour"),
            ));
        }
    }
    if let Some(cap) = policy.max_loss_per_day {
        let start = state.clock_now() - state.clock_now().rem_euclid(86_400);
        let net: f64 = sqlx::query_scalar(
            "SELECT CAST(COALESCE(SUM(net), 0) AS REAL) FROM trades \
             WHERE account_id = ? AND closed_at >= ?",
        )
        .bind(account)
        .bind(start)
        .fetch_one(state.reader())
        .await
        .map_err(ApiError::internal)?;
        if net <= -cap {
            return Err(refuse(
                "daily_loss",
                format!("the agent's daily loss cap is {cap} and today's net is {net}"),
            ));
        }
    }
    Ok(())
}

/// 51.8: the modes a token holds, for the Settings list. One row per account.
pub(crate) async fn modes_of(
    pool: &sqlx::SqlitePool,
    token: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT account_id, mode, ui_money FROM agent_modes WHERE token_id = ? ORDER BY account_id",
    )
    .bind(token)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(account, mode, ui_money)| {
            json!({ "accountId": account, "mode": mode, "uiMoney": ui_money != 0 })
        })
        .collect())
}

/// 64.4: stop all of this user's agents at once. Every mode becomes `none`,
/// the terminal UI money switch is cleared, server scripts are disarmed and
/// in-flight idempotency keys are dropped; one audit row records the action.
pub async fn stop_all(
    axum::extract::State(state): axum::extract::State<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
) -> Result<axum::Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|axum::Extension(info)| info);
    crate::api_tokens::session_only(auth).await?;
    let user_id = crate::auth::acting_user(&state, auth).await?;
    let _orders = ORDERS.lock().await;
    let now = state.clock_now();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let paused = sqlx::query(
        "UPDATE agent_modes SET mode = 'none', ui_money = 0, updated_at = ? \
         WHERE token_id IN (SELECT id FROM api_tokens WHERE user_id = ?)",
    )
    .bind(now)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let scripts = sqlx::query(
        "UPDATE scripts SET armed = 0, arm_last_bar_time = NULL, arm_limit_failures = 0 \
         WHERE user_id = ? AND armed = 1",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    let keys = sqlx::query("DELETE FROM agent_acceptances WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        Some(user_id),
        &crate::audit::actor(auth),
        "agents.stop_all",
        None,
        json!({
            "paused": paused.rows_affected(),
            "scriptsDisarmed": scripts.rows_affected(),
            "keysCleared": keys.rows_affected(),
        }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for agents.stop_all: {error}");
    }
    Ok(axum::Json(json!({
        "ok": true,
        "paused": paused.rows_affected(),
        "scriptsDisarmed": scripts.rows_affected(),
        "keysCleared": keys.rows_affected(),
    })))
}

/// 51.7: the owner confirms a draft a `confirm`-mode agent wrote. The mode and
/// the simulated-account rule do not apply (a human is the gate, and a live
/// account is exactly what this mode is for); the caps still do.
pub(crate) async fn guard_owner(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    policy: &Policy,
    body: &PlaceBody,
) -> Result<(), ApiError> {
    guard_caps(
        state,
        token,
        account,
        policy,
        "owner",
        body.symbol.trim(),
        body.lots,
    )
    .await
}

/// 51.9: a money command in the tab passes the order gate before it runs. The
/// agent needs an active mode on that account and the owner's switch; the caps,
/// kill switch and account state are `guard_caps`, so a refusal reads the same
/// as `order_execute`'s.
pub(crate) async fn guard_ui(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    symbol: &str,
    lots: f64,
) -> Result<(), ApiError> {
    // Same lock as stop-all and the placing paths: read the mode fresh.
    let _orders = ORDERS.lock().await;
    let policy = policy(state, token, account).await?;
    if policy.mode() == "none" {
        return Err(refuse(
            "agent_mode",
            format!("the agent has no mode on {account}"),
        ));
    }
    if !policy.ui_money {
        return Err(refuse(
            "ui_money_disabled",
            "money commands through the terminal UI are off for this agent and account",
        ));
    }
    guard_caps(state, token, account, &policy, "owner", symbol, lots).await
}

/// Lots already committed on this account: open positions plus working orders.
async fn open_lots(state: &AppState, account: &str) -> Result<f64, ApiError> {
    let store = crate::broker::BrokerStore::new(state.pool.clone());
    let cell = match state.paper().broker(&store, account).await {
        Ok(cell) => cell,
        // No paper state: the account holds nothing this path can see. The cap
        // therefore bounds paper/lab exposure only (51.6).
        Err(error) if error.parts().0 == "not_found" => return Ok(0.0),
        Err(error) => return Err(error),
    };
    let broker = cell.lock().await;
    let positions: f64 = broker.positions(account).iter().map(|row| row.lots).sum();
    // `orders()` keeps filled and cancelled rows too; only a working one is
    // still committed.
    let orders: f64 = broker
        .orders(account)
        .iter()
        .filter(|order| order.status == oc_core::broker::OrderStatus::Working)
        .map(|row| row.lots)
        .sum();
    Ok(positions + orders)
}

/// One draft as the tools return it.
fn draft_json(
    id: &str,
    account: &str,
    token: &TokenRow,
    body: &PlaceBody,
    created_at: i64,
    expires_at: i64,
    state: &str,
) -> Value {
    json!({
        "id": id,
        "accountId": account,
        "origin": crate::agents::actor(&token.id),
        "symbol": body.symbol,
        "side": body.side,
        "kind": body.kind,
        "lots": body.lots,
        "price": body.price,
        "stop": body.stop,
        "take": body.take,
        "createdAt": created_at,
        "expiresAt": expires_at,
        "state": state,
    })
}

/// 51.6: an open draft whose window has passed is dead. Nothing else sweeps, so
/// every propose/confirm does it in one statement; 51.7's list can trust the
/// `open` state.
pub(crate) async fn sweep(state: &AppState) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE order_drafts SET state = 'expired' WHERE state = 'open' AND expires_at <= ?",
    )
    .bind(state.clock_now())
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

/// The account of one draft, for the audit row of a `confirm`/`cancel` call.
pub(crate) async fn draft_account(state: &AppState, id: &str) -> Result<Option<String>, ApiError> {
    sqlx::query_scalar("SELECT account_id FROM order_drafts WHERE id = ?")
        .bind(id)
        .fetch_optional(state.reader())
        .await
        .map_err(ApiError::internal)
}

/// `order_propose`: write a draft, place nothing.
pub(crate) async fn propose(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    body: PlaceBody,
    note: &str,
    policy: &Policy,
) -> Result<Value, ApiError> {
    sweep(state).await?;
    guard(state, token, account, policy, "propose", &body).await?;
    let id = crate::api_tokens::random_hex::<16>().map_err(ApiError::internal)?;
    let now = state.clock_now();
    let expires = now + DRAFT_SECONDS;
    sqlx::query(
        "INSERT INTO order_drafts (id, token_id, account_id, symbol, side, kind, lots, price, \
         stop, take, note, created_at, expires_at, state, user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'open', ?)",
    )
    .bind(&id)
    .bind(&token.id)
    .bind(account)
    .bind(&body.symbol)
    .bind(serde_json::to_string(&body.side).expect("side serialises"))
    .bind(serde_json::to_string(&body.kind).expect("kind serialises"))
    .bind(body.lots)
    .bind(body.price)
    .bind(body.stop)
    .bind(body.take)
    .bind(note.chars().take(1_000).collect::<String>())
    .bind(now)
    .bind(expires)
    .bind(token.user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let value = draft_json(&id, account, token, &body, now, expires, "open");
    // 51.7: a `confirm`-mode draft also goes to Telegram, with buttons. A
    // `propose` draft waits in the terminal only.
    if policy.mode() == "confirm" {
        let notice = crate::notifier::DraftNotice {
            id: &id,
            account,
            symbol: &body.symbol,
            side: match body.side {
                oc_core::broker::Side::Buy => "buy",
                oc_core::broker::Side::Sell => "sell",
            },
            lots: body.lots,
            price: body.price,
            stop: body.stop,
            take: body.take,
            expires_at: expires,
            note,
        };
        let mut text = crate::notifier::draft_text(&notice);
        let simulated = simulated_account(state, account).await;
        if !simulated {
            text.push_str("\nConfirm in the terminal: a live account needs the PIN.");
        }
        tokio::spawn(crate::notifier::draft_prompt(id.clone(), text, simulated));
    }
    Ok(value)
}

/// `order_cancel_draft`: only this token's own, only while open.
pub(crate) async fn cancel(
    state: &AppState,
    token: &TokenRow,
    id: &str,
) -> Result<Value, ApiError> {
    let changed = sqlx::query(
        "UPDATE order_drafts SET state = 'cancelled' WHERE id = ? AND token_id = ? \
         AND state = 'open'",
    )
    .bind(id)
    .bind(&token.id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if changed.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(json!({ "id": id, "state": "cancelled" }))
}

/// `order_confirm`: execute a draft this token proposed, once.
pub(crate) async fn confirm(
    state: &AppState,
    token: &TokenRow,
    id: &str,
    idempotency_key: &str,
) -> Result<Value, ApiError> {
    let raw_key = idempotency_key.trim();
    if raw_key.is_empty() {
        return Err(bad_request("`idempotencyKey` is required"));
    }
    let request_fingerprint = confirm_fingerprint(id);
    // One lock covers ledger lookup and placement; ORDERS already serialises
    // money calls, so there is no second lock order.
    let _orders = ORDERS.lock().await;
    if let Some(answer) = remembered_answer(state, token, raw_key, &request_fingerprint).await? {
        return Ok(answer);
    }
    let row: Option<DraftRow> = sqlx::query_as(
        "SELECT account_id, symbol, side, kind, lots, price, stop, take, expires_at, state, \
             token_id, result_json FROM order_drafts WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((
        account,
        symbol,
        side,
        kind,
        lots,
        price,
        stop,
        take,
        expires,
        draft_state,
        owner,
        result_json,
    )) = row
    else {
        return Err(not_found());
    };
    if owner != token.id {
        return Err(not_found());
    }
    if !crate::agents::account_visible(state, token, &account).await? {
        return Err(not_found());
    }
    // A ledger row can be lost between the placement and the reply; the
    // executed draft still carries the order id, so return the same accepted.
    if draft_state == "executed" {
        if let Some(result) = result_json
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        {
            if let Some(order_id) = result.pointer("/order/order_id").and_then(Value::as_str) {
                let answer = accepted(order_id);
                remember_answer(state, token, raw_key, &request_fingerprint, &answer).await?;
                return Ok(answer);
            }
        }
    }
    sweep(state).await?;
    if expires <= state.clock_now() {
        return Err(refuse("draft_expired", "the draft expired unconfirmed"));
    }
    let body = PlaceBody {
        idempotency_key: scoped_broker_key(state, token, raw_key),
        symbol,
        side: serde_json::from_str(&side).map_err(|_| not_found())?,
        kind: serde_json::from_str(&kind).map_err(|_| not_found())?,
        lots,
        price,
        stop,
        take,
        plan: None,
        confirm_unknown: false,
    };
    // A human confirmation is 51.7's job: an agent may only place a draft
    // itself in `auto` mode, so `confirm` cannot be self-approved.
    let policy = policy(state, token, &account).await?;
    guard(state, token, &account, &policy, "auto", &body).await?;
    let placed = execute_draft(
        state,
        token,
        id,
        &account,
        body,
        &crate::agents::actor(&token.id),
        "agent",
    )
    .await?;
    let accepted_id = placed
        .pointer("/order/order/order_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("the confirmed draft returned no order id"))?;
    let answer = accepted(accepted_id);
    remember_answer(state, token, raw_key, &request_fingerprint, &answer).await?;
    Ok(answer)
}

/// `order_execute`: `auto` only, no draft.
pub(crate) async fn execute_direct(
    state: &AppState,
    token: &TokenRow,
    account: &str,
    mut body: PlaceBody,
) -> Result<Value, ApiError> {
    if body.confirm_unknown {
        return Err(human_confirmation_required());
    }
    let raw_key = body.idempotency_key.trim().to_owned();
    if raw_key.is_empty() {
        return Err(bad_request("`idempotencyKey` is required"));
    }
    let request_fingerprint = execute_fingerprint(account, &body);
    // The caps check and the placement it authorises share one lock, so two
    // parallel calls cannot both fit the last open-lot slot.
    let _orders = ORDERS.lock().await;
    if let Some(answer) = remembered_answer(state, token, &raw_key, &request_fingerprint).await? {
        return Ok(answer);
    }
    body.idempotency_key = scoped_broker_key(state, token, &raw_key);
    // Re-read under the lock: stop-all may have paused this agent meanwhile.
    let current_policy = policy(state, token, account).await?;
    guard(state, token, account, &current_policy, "auto", &body).await?;
    let placed = crate::trading_api::submit(
        state,
        token.user_id,
        account,
        body,
        &crate::agents::actor(&token.id),
        Some(&crate::api_tokens::TokenPolicy {
            max_lots: token.max_lots(),
            symbols: token.symbols(),
        }),
        "agent",
    )
    .await?;
    let accepted_id = placed
        .pointer("/order/order_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("the placement returned no order id"))?;
    let answer = accepted(accepted_id);
    remember_answer(state, token, &raw_key, &request_fingerprint, &answer).await?;
    Ok(answer)
}

/// Mark the draft executed, then place it. The conditional update is the only
/// thing between "open" and an order, so a double confirm cannot double place.
async fn execute_draft(
    state: &AppState,
    token: &TokenRow,
    id: &str,
    account: &str,
    body: PlaceBody,
    actor: &str,
    client: &str,
) -> Result<Value, ApiError> {
    let claimed = sqlx::query(
        "UPDATE order_drafts SET state = 'executed' WHERE id = ? AND token_id = ? \
         AND state = 'open' AND expires_at > ?",
    )
    .bind(id)
    .bind(&token.id)
    .bind(state.clock_now())
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if claimed.rows_affected() == 0 {
        // The draft either expired between the two statements or was already
        // claimed; say which.
        let row_state: Option<String> =
            sqlx::query_scalar("SELECT state FROM order_drafts WHERE id = ?")
                .bind(id)
                .fetch_optional(state.reader())
                .await
                .map_err(ApiError::internal)?;
        return Err(match row_state.as_deref() {
            Some("expired") => refuse("draft_expired", "the draft expired unconfirmed"),
            _ => refuse(
                "draft_not_open",
                "the draft was already confirmed, cancelled or expired",
            ),
        });
    }
    let placed = crate::trading_api::submit(
        state,
        token.user_id,
        account,
        body,
        actor,
        Some(&crate::api_tokens::TokenPolicy {
            max_lots: token.max_lots(),
            symbols: token.symbols(),
        }),
        client,
    )
    .await;
    match &placed {
        Ok(value) => {
            let result = value.to_string();
            sqlx::query("UPDATE order_drafts SET result_json = ? WHERE id = ?")
                .bind(result)
                .bind(id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        }
        Err(error) => {
            let (code, message, _) = error.parts();
            if code == "unknown_order_pending" {
                // The draft was not executed: leave it open for the owner to
                // confirm explicitly once the unknown order is settled.
                sqlx::query(
                    "UPDATE order_drafts SET state = 'open', result_json = NULL \
                     WHERE id = ? AND state = 'executed'",
                )
                .bind(id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
            } else {
                let result = json!({ "error": { "code": code, "message": message } }).to_string();
                sqlx::query(
                    "UPDATE order_drafts SET state = 'failed', result_json = ? WHERE id = ?",
                )
                .bind(result)
                .bind(id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
            }
        }
    }
    let value = placed?;
    Ok(json!({ "executed": true, "id": id, "accountId": account, "order": value }))
}

/// One draft as the owner's list and sheet need it.
struct Draft {
    token_id: String,
    account: String,
    symbol: String,
    side: String,
    kind: String,
    lots: f64,
    price: Option<f64>,
    stop: Option<f64>,
    take: Option<f64>,
    expires_at: i64,
    state: String,
}

type FullDraft = (
    String,
    String,
    String,
    String,
    String,
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    i64,
    String,
);

/// The join `list` reads: the draft, its account label, and the note.
type DraftListRow = (
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    String,
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    String,
    i64,
    i64,
);

const DRAFT_COLUMNS: &str =
    "token_id, account_id, symbol, side, kind, lots, price, stop, take, expires_at, state";

async fn draft_of(
    state: &AppState,
    user_id: Option<i64>,
    id: &str,
) -> Result<Option<Draft>, ApiError> {
    let row: Option<FullDraft> = sqlx::query_as(&format!(
        "SELECT {DRAFT_COLUMNS} FROM order_drafts \
         WHERE id = ? AND (? IS NULL OR user_id = ?)"
    ))
    .bind(id)
    .bind(user_id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(row.map(
        |(token_id, account, symbol, side, kind, lots, price, stop, take, expires_at, state)| {
            Draft {
                token_id,
                account,
                symbol,
                side,
                kind,
                lots,
                price,
                stop,
                take,
                expires_at,
                state,
            }
        },
    ))
}

/// What a draft risks, in money and in percent of the account's equity. The
/// distance is measured on the entry the draft would fill at: its own limit
/// price, else the newest quote. No stop, no entry or no contract spec means
/// no number, never a guessed one.
async fn risk(
    state: &AppState,
    account: &str,
    symbol: &str,
    lots: f64,
    price: Option<f64>,
    stop: Option<f64>,
) -> (Option<f64>, Option<f64>) {
    let entry = price.or_else(|| {
        state
            .ticks()
            .latest(symbol)
            .map(|tick| (tick.bid + tick.ask) / 2.0)
    });
    let (Some(entry), Some(stop)) = (entry, stop) else {
        return (None, None);
    };
    let Some(spec) = crate::paper::symbol_spec(state, symbol) else {
        return (None, None);
    };
    let raw = spec.risk_amount(lots, entry, stop);
    let conversion_ttl = crate::liveness::conversion_ttl(state).await;
    let store = crate::broker::BrokerStore::new(state.pool.clone());
    let Ok(cell) = state.paper().broker(&store, account).await else {
        return (None, None);
    };
    // A draft list is a read: feed the converter quotes into a copy so a
    // tick cannot fill a resting order or hit a stop on the live book.
    let mut broker = cell.lock().await.clone();
    broker.set_freshness_time(state.clock_now());
    crate::paper::feed_conversions(
        state,
        &mut broker,
        account,
        &[symbol.to_owned()],
        conversion_ttl,
    );
    let Ok(rate) = broker.conversion(symbol) else {
        return (None, None);
    };
    let money = raw * rate;
    let equity = broker.balance(account).map(|row| row.equity);
    let percent = equity
        .filter(|value| *value > 0.0)
        .map(|value| money / value * 100.0);
    (Some(money), percent)
}

/// `GET /api/trading/drafts`: the open drafts, oldest expiry first. The owner
/// sees every account, as with the rest of `/api`.
pub(crate) async fn list(state: &AppState, user_id: Option<i64>) -> Result<Value, ApiError> {
    sweep(state).await?;
    let rows: Vec<DraftListRow> = sqlx::query_as(
        "SELECT d.id, d.account_id, a.label, d.token_id, d.symbol, d.side, d.kind, d.lots, \
             d.price, d.stop, d.take, d.note, d.created_at, d.expires_at \
             FROM order_drafts d LEFT JOIN accounts a ON a.id = d.account_id \
             WHERE d.state = 'open' AND (? IS NULL OR d.user_id = ?) \
             ORDER BY d.expires_at ASC LIMIT 100",
    )
    .bind(user_id)
    .bind(user_id)
    .fetch_all(state.reader())
    .await
    .map_err(ApiError::internal)?;
    let mut drafts = Vec::with_capacity(rows.len());
    for (
        id,
        account,
        label,
        token_id,
        symbol,
        side,
        kind,
        lots,
        price,
        stop,
        take,
        note,
        created,
        expires,
    ) in rows
    {
        let (risk_money, risk_percent) = risk(state, &account, &symbol, lots, price, stop).await;
        drafts.push(json!({
            "id": id,
            "accountId": account,
            "accountLabel": label,
            "origin": crate::agents::actor(&token_id),
            "symbol": symbol,
            "side": serde_json::from_str::<Value>(&side).unwrap_or(Value::Null),
            "kind": serde_json::from_str::<Value>(&kind).unwrap_or(Value::Null),
            "lots": lots,
            "price": price,
            "stop": stop,
            "take": take,
            "note": note,
            "riskMoney": risk_money,
            "riskPercent": risk_percent,
            "createdAt": created,
            "expiresAt": expires,
        }));
    }
    Ok(json!({ "drafts": drafts }))
}

/// `POST /api/trading/drafts/{id}/confirm`: the owner places a draft. The caps
/// still apply; the mode and the simulated-account rule do not (the PIN is the
/// gate on a live account). The trade is audited as the agent's, the
/// confirmation as the owner's.
pub(crate) async fn owner_confirm(
    state: &AppState,
    user_id: Option<i64>,
    id: &str,
    actor: &str,
    channel: &str,
    confirm_unknown: bool,
) -> Result<Value, ApiError> {
    sweep(state).await?;
    let Some(draft) = draft_of(state, user_id, id).await? else {
        return Err(not_found());
    };
    // The sweep above turns a stale row into `expired`, so test both: a draft
    // that died on its own says `draft_expired`, one already acted on says
    // `draft_not_open`.
    if draft.state == "expired" || draft.expires_at <= state.clock_now() {
        return Err(refuse("draft_expired", "the draft expired unconfirmed"));
    }
    if draft.state != "open" {
        return Err(refuse(
            "draft_not_open",
            "the draft is already confirmed, cancelled, rejected or expired",
        ));
    }
    let token = crate::api_tokens::by_id(state, &draft.token_id)
        .await?
        .ok_or_else(not_found)?;
    let policy = policy(state, &token, &draft.account).await?;
    // `none` is the owner's pause: it also stops drafts written before the
    // pause. `propose` and `confirm` both expect this sheet to execute.
    if policy.mode() == "none" {
        return Err(refuse(
            "agent_mode",
            "the agent's mode on this account is none; drafts are paused",
        ));
    }
    let body = PlaceBody {
        idempotency_key: format!("draft:{id}"),
        symbol: draft.symbol,
        side: serde_json::from_str(&draft.side).map_err(|_| not_found())?,
        kind: serde_json::from_str(&draft.kind).map_err(|_| not_found())?,
        lots: draft.lots,
        price: draft.price,
        stop: draft.stop,
        take: draft.take,
        plan: None,
        confirm_unknown,
    };
    let _slot = ORDERS.lock().await;
    guard_owner(state, &token, &draft.account, &policy, &body).await?;
    let value = execute_draft(
        state,
        &token,
        id,
        &draft.account,
        body,
        &crate::agents::actor(&token.id),
        "agent",
    )
    .await?;
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        user_id,
        actor,
        "draft.confirm",
        Some(&draft.account),
        json!({ "id": id, "origin": crate::agents::actor(&token.id), "channel": channel }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for draft.confirm: {error}");
    }
    Ok(value)
}

/// `POST /api/trading/drafts/{id}/reject`: no order, and the row says why.
pub(crate) async fn owner_reject(
    state: &AppState,
    user_id: Option<i64>,
    id: &str,
    actor: &str,
    channel: &str,
) -> Result<Value, ApiError> {
    let changed = sqlx::query(
        "UPDATE order_drafts SET state = 'rejected' \
         WHERE id = ? AND state = 'open' AND (? IS NULL OR user_id = ?)",
    )
    .bind(id)
    .bind(user_id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if changed.rows_affected() == 0 {
        return Err(not_found());
    }
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        user_id,
        actor,
        "draft.reject",
        None,
        json!({ "id": id, "channel": channel }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for draft.reject: {error}");
    }
    Ok(json!({ "id": id, "state": "rejected" }))
}

/// 51.7: one Telegram button press. Returns the text to show on the button.
pub(crate) async fn callback(state: &AppState, data: &str) -> String {
    let Some((action, id)) = crate::notifier::parse_callback(data) else {
        return "Unknown action".to_owned();
    };
    if action == "reject" {
        return match owner_reject(state, None, id, "owner", "telegram").await {
            Ok(_) => "Rejected".to_owned(),
            Err(error) => {
                tracing::warn!("telegram reject {id}: {}", error.parts().1);
                if error.parts().0 == "draft_expired" {
                    "The draft expired".to_owned()
                } else {
                    "Could not reject the draft".to_owned()
                }
            }
        };
    }
    match draft_account(state, id).await {
        Ok(Some(account)) => {
            if !simulated_account(state, &account).await {
                // A button cannot type the PIN a live account needs.
                return "Confirm this draft in the terminal: a live account needs the PIN"
                    .to_owned();
            }
        }
        Ok(None) => return "No such draft".to_owned(),
        Err(error) => {
            tracing::warn!("telegram confirm {id}: {}", error.parts().1);
            return "Could not confirm the draft".to_owned();
        }
    }
    match owner_confirm(state, None, id, "owner", "telegram", false).await {
        Ok(_) => "Confirmed and placed".to_owned(),
        Err(error) => {
            tracing::warn!("telegram confirm {id}: {}", error.parts().1);
            if error.parts().0 == "draft_expired" {
                "The draft expired".to_owned()
            } else {
                "Could not confirm the draft".to_owned()
            }
        }
    }
}

async fn simulated_account(state: &AppState, account: &str) -> bool {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT platform, secret_id FROM accounts WHERE id = ?")
            .bind(account)
            .fetch_optional(state.reader())
            .await
            .ok()
            .flatten();
    let Some((platform, secret_id)) = row else {
        return false;
    };
    crate::trading_api::simulated(state, &platform, account, secret_id.as_deref())
        .await
        .unwrap_or(false)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such draft")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(mode: &str) -> Policy {
        Policy {
            mode: mode.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn the_mode_ladder_is_none_propose_confirm_auto() {
        assert!(!self::policy("none").allows("propose"));
        assert!(self::policy("propose").allows("propose"));
        assert!(!self::policy("propose").allows("confirm"));
        assert!(self::policy("confirm").allows("propose"));
        assert!(self::policy("confirm").allows("confirm"));
        assert!(!self::policy("confirm").allows("auto"));
        assert!(self::policy("auto").allows("auto"));
        assert!(MODES.contains(&"none"));
    }
}

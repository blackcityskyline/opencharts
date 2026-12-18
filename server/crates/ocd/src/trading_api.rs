//! Trading routes on the paper broker (docs/ROADMAP.md → 44.2).
//!
//! Every route layers the same guard: an authenticated caller, the token's
//! `trade` scope (a session counts), the account's `trading_enabled`, the
//! global kill switch off, and the PIN unlock except for `paper` accounts,
//! where nothing is at stake. `trading::require_trading` is the contract for
//! the browser; this module is the one place that knows the paper exemption.
//!
//! A trade token's `maxLots` and symbol list are enforced here, because the
//! route-wide middleware (`api_tokens::require`) cannot see the order body.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use oc_core::{
    broker::{
        BrokerAdapter, BrokerError, OrderIntent, OrderPatch, OrderType, PaperBroker, PartClose,
        Side,
    },
    tradeplan::{PlanSide, TradePlan},
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::{
    api_tokens::TokenPolicy,
    audit,
    auth::{ApiError, AuthInfo},
    broker::BrokerStore,
    paper, trading, AppState,
};

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn forbidden(code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, message)
}

/// One audit row per action; a failed write never undoes the action.
pub(crate) async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    account: &str,
    detail: Value,
    result: &str,
) {
    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        action,
        Some(account),
        detail,
        result,
    )
    .await
    {
        tracing::warn!("audit write failed for {action}: {error}");
    }
}

/// The same as `log`, for a caller that already knows its actor (the agent
/// path, 51.6).
async fn log_as(
    state: &AppState,
    user_id: Option<i64>,
    actor: &str,
    action: &str,
    account: &str,
    detail: Value,
    result: &str,
) {
    if let Err(error) = audit::record_for(
        &state.pool,
        user_id,
        actor,
        action,
        Some(account),
        detail,
        result,
    )
    .await
    {
        tracing::warn!("audit write failed for {action}: {error}");
    }
}

pub(crate) fn header_account(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get("x-ocd-account")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .ok_or_else(|| forbidden("account_required", "X-OCD-Account is required"))
}

/// The five conditions, in the order the UI explains them. `path` is set for
/// the `/accounts/:id/...` reads and must agree with the header.
pub(crate) async fn authorize(
    state: &AppState,
    auth: Option<&AuthInfo>,
    headers: &HeaderMap,
    path: Option<&str>,
) -> Result<(), ApiError> {
    let Some(auth) = auth else {
        return Err(ApiError::unauthorized());
    };
    if auth.is_network() {
        return Err(forbidden(
            "open_network",
            "open-network access never trades",
        ));
    }
    let account = header_account(headers)?;
    if path.is_some_and(|path| path != account) {
        return Err(bad("`X-OCD-Account` must name the account in the path"));
    }
    // 69.3: the header may only name the caller's own account.
    let row: Option<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT platform, trading_enabled, secret_id FROM accounts \
         WHERE id = ? AND (? IS NULL OR user_id = ?)",
    )
    .bind(&account)
    .bind(auth.user_id())
    .bind(auth.user_id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((platform, enabled, secret_id)) = row else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such account",
        ));
    };
    if enabled == 0 {
        return Err(forbidden(
            "account_disabled",
            "trading is disabled for this account",
        ));
    }
    if trading::kill_switch(state).await? {
        return Err(forbidden("kill_switch", "the kill switch is on"));
    }
    // Nothing is at stake on a simulator: no PIN, no idle timeout. The
    // exemption comes from the adapter, not from the account label: a `paper`
    // label over a real adapter still needs the unlock.
    if auth.is_session()
        && !simulated(state, &platform, &account, secret_id.as_deref()).await?
        && !trading::is_unlocked(state, auth.user_id(), headers).await?
    {
        return Err(forbidden("locked", "trading is locked"));
    }
    Ok(())
}

/// Does the account really run an in-memory broker? A paper account answers
/// through its loaded `PaperBroker`; any other platform asks the adapter
/// factory, and one that cannot be built counts as real (unlock required).
pub(crate) async fn simulated(
    state: &AppState,
    platform: &str,
    account: &str,
    secret_id: Option<&str>,
) -> Result<bool, ApiError> {
    if platform == "paper" {
        let store = crate::broker::BrokerStore::new(state.pool.clone());
        let cell = state.paper().broker(&store, account).await?;
        return Ok(cell.lock().await.simulated());
    }
    let Some(factory) = state.adapters() else {
        return Ok(false);
    };
    let (Some(secret_id), Some(store)) = (secret_id, state.secrets()) else {
        return Ok(false);
    };
    // 69.7: the credential takes its owner's key; an account with no user is
    // treated as real, so the guard asks for the PIN.
    let owner: Option<i64> = sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .flatten();
    let Some(owner) = owner else {
        return Ok(false);
    };
    let Some(credential) = store
        .get(Some(owner), secret_id)
        .await
        .map_err(ApiError::internal)?
    else {
        return Ok(false);
    };
    // A broken adapter is a real account as far as the guard is concerned.
    Ok(factory(platform, &credential)
        .map(|adapter| adapter.simulated())
        .unwrap_or(false))
}

fn enforce(policy: Option<&TokenPolicy>, symbol: &str, lots: f64) -> Result<(), ApiError> {
    let Some(policy) = policy else {
        return Ok(());
    };
    if !policy.symbols.iter().any(|allowed| allowed == symbol) {
        return Err(forbidden(
            "symbol_not_allowed",
            "the API token does not allow this symbol",
        ));
    }
    if policy.max_lots.is_some_and(|max| lots > max + 1e-9) {
        return Err(forbidden(
            "max_lots",
            "the order is larger than the API token allows",
        ));
    }
    Ok(())
}

pub(crate) fn broker_error(error: BrokerError) -> ApiError {
    match error {
        BrokerError::UnknownAccount => ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_account",
            "the broker does not know this account",
        ),
        BrokerError::UnknownOrder => ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such order or position",
        ),
        BrokerError::IdempotencyReuseMismatch => ApiError::new(
            StatusCode::CONFLICT,
            "idempotency_mismatch",
            "this idempotency key belongs to a different order",
        ),
        BrokerError::TooLarge => bad("the close is larger than the position"),
        BrokerError::NotSupported => bad("the broker does not support this action"),
        BrokerError::Rejected(reason) => bad(reason),
        BrokerError::UnknownOutcome(reason) => ApiError::new(
            StatusCode::CONFLICT,
            "unknown_outcome",
            format!("{reason}; check the account before retrying"),
        ),
    }
}

async fn cell(
    state: &AppState,
    account: &str,
) -> Result<(BrokerStore, Arc<Mutex<PaperBroker>>), ApiError> {
    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, account).await?;
    Ok((store, cell))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceBody {
    pub idempotency_key: String,
    pub symbol: String,
    pub side: Side,
    pub kind: OrderType,
    pub lots: f64,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub stop: Option<f64>,
    #[serde(default)]
    pub take: Option<f64>,
    /// A `TradePlan` to manage the trade after the fill (44.3).
    #[serde(default)]
    pub plan: Option<Value>,
}

/// `POST /api/trading/orders`. The key is required, so a retried request is
/// the same order; the broker's own idempotency table enforces it.
pub async fn place(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    policy: Option<Extension<TokenPolicy>>,
    headers: HeaderMap,
    Json(body): Json<PlaceBody>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let policy = policy.as_ref().map(|Extension(policy)| policy);
    authorize(&state, auth, &headers, None).await?;
    let account = header_account(&headers)?;
    // The tab that placed it (44.7): 42.9 may ask that client for screenshots.
    let client = headers
        .get("x-ocd-client")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();

    let value = match auth.and_then(AuthInfo::token_id) {
        // 51.6: an agent uses `/api` only in `auto` mode, with its caps. The
        // same gate runs for MCP `order_execute` before it reaches `submit`.
        Some(id) => {
            let row = crate::api_tokens::by_id(&state, id)
                .await?
                .ok_or_else(ApiError::unauthorized)?;
            let agent = crate::agent_trade::policy(&state, &row, &account).await?;
            let _slot = crate::agent_trade::ORDERS.lock().await;
            crate::agent_trade::guard(&state, &row, &account, &agent, "auto", &body).await?;
            submit(
                &state,
                Some(crate::auth::acting_user(&state, auth).await?),
                &account,
                body,
                &audit::actor(auth),
                policy,
                &client,
            )
            .await?
        }
        None => {
            submit(
                &state,
                Some(crate::auth::acting_user(&state, auth).await?),
                &account,
                body,
                &audit::actor(auth),
                policy,
                &client,
            )
            .await?
        }
    };
    Ok(Json(value))
}

/// 51.6: an API token may modify, cancel or close over /api only in `auto`
/// mode on that account. Drafts and the caps live on the MCP surface.
pub(crate) async fn agent_api_gate(
    state: &AppState,
    auth: Option<&AuthInfo>,
    account: &str,
) -> Result<(), ApiError> {
    let Some(id) = auth.and_then(AuthInfo::token_id) else {
        return Ok(());
    };
    let row = crate::api_tokens::by_id(state, id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let policy = crate::agent_trade::policy(state, &row, account).await?;
    if policy.mode() != "auto" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "agent_mode",
            format!(
                "the agent's mode on this account is {:?}; /api write routes need `auto` (use MCP for drafts)",
                policy.mode()
            ),
        ));
    }
    Ok(())
}

/// The order path shared by `POST /api/trading/orders` and an agent's
/// `order_execute`/`order_confirm` (51.6). `actor` is the audit actor, so the
/// row names the agent when an agent placed it.
pub(crate) async fn submit(
    state: &AppState,
    user_id: Option<i64>,
    account: &str,
    body: PlaceBody,
    actor: &str,
    policy: Option<&TokenPolicy>,
    client: &str,
) -> Result<Value, ApiError> {
    let symbol = body.symbol.trim().to_uppercase();
    if symbol.is_empty() {
        return Err(bad("`symbol` is required"));
    }
    if body.idempotency_key.trim().is_empty() {
        return Err(bad("`idempotencyKey` is required"));
    }
    if !body.lots.is_finite() || body.lots <= 0.0 {
        return Err(bad("`lots` must be positive"));
    }
    enforce(policy, &symbol, body.lots)?;
    let spec = paper::symbol_spec(state, &symbol)
        .ok_or_else(|| bad(format!("no contract spec for {symbol}")))?;
    let plan = match body.plan.as_ref() {
        Some(value) => {
            let plan: TradePlan = serde_json::from_value(value.clone())
                .map_err(|error| bad(format!("invalid plan: {error}")))?;
            if body.kind != OrderType::Market {
                return Err(bad("a managed plan needs a market order for now"));
            }
            if body.stop.is_none() {
                return Err(bad("a managed plan needs a stop"));
            }
            Some(plan)
        }
        None => None,
    };

    let intent = OrderIntent {
        symbol: symbol.clone(),
        side: body.side,
        kind: body.kind,
        lots: body.lots,
        price: body.price,
        stop: body.stop,
        take: body.take,
    };
    let (store, cell) = cell(state, account).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let (result, events, snapshot, breach, cost_used) = {
        let mut broker = cell.lock().await;
        // 70.20: a dead feed must not look fresh because no tick moved the
        // broker's clock; requests measure quote age against wall time.
        broker.set_freshness_time(state.clock_now());
        // 52.1: the lab model's limits are checked once, here, in front of the
        // broker, so every order path (and the web UI) sees the same refusal.
        // The row is read after the lock (52.5), so a finish that holds it
        // cannot be overtaken by an order that read `active` before it; and
        // status still comes before `on_tick`, so a paused account cannot fill
        // a resting order on the way to being refused.
        let lab = crate::lab::account(&state.pool, user_id, account).await?;
        crate::lab::status(&lab).map_err(|breach| crate::lab::api(&breach))?;
        broker.set_symbol_spec(&symbol, spec);
        // 70.16: leverage is an account setting, and the margin model needs it
        // on every book load; a live row's edit must reach the loaded broker.
        broker.set_leverage(lab.leverage);
        // 57.3/70.3: the same venue grid the manager sizes with is the grid
        // the broker refuses an order by, so a size the venue would refuse
        // never fills on paper either.
        let rules = crate::paper::lot_rules(state, &symbol);
        broker.set_execution_spec(
            &symbol,
            oc_core::broker::ExecutionSpec {
                tick_size: spec.tick_size,
                tick_value: spec.tick_value,
                contract_size: spec.contract_size,
                lot_step: rules.lot_step,
                min_lot: rules.min_lot,
                max_lot: rules.max_lot,
                min_stop: rules.min_stop,
            },
        );
        // 70.16: the converter may not be in this book, so its live quote is
        // read from the tick bus before the fill and the mark.
        crate::paper::feed_conversions(
            &state,
            &mut broker,
            account,
            &[symbol.clone()],
            conversion_ttl,
        );
        // 56.2: an account on a cost profile pays that profile's numbers for
        // this order. A profile that cannot be resolved refuses the order: a
        // silent fall back to a free default is a wrong number in a fill.
        // ponytail: the broker holds one cost set, so a later order on another
        // symbol also changes what a resting order or open position pays; the
        // shared execution model of 56.6 gives every order and position its
        // own snapshot.
        let cost_used = if lab.cost_profile.is_empty() {
            serde_json::Value::Null
        } else {
            let now = state.clock_now();
            let cost =
                crate::costs::resolve(state, user_id, &lab.cost_profile, &symbol, now).await?;
            broker.set_costs(oc_core::broker::CostModel {
                spread: "fixed".to_owned(),
                spread_pips: cost.spread_pips,
                commission_per_lot: cost.commission_per_lot,
                swap: cost.swap,
                // ponytail: a cost profile carries the switch, not a per-side
                // overnight rate. Zero until `costs` grows the two numbers;
                // the old bool charged nothing either.
                swap_long: 0.0,
                swap_short: 0.0,
                slippage_pips: cost.slippage_pips,
            });
            json!({
                "profile": lab.cost_profile,
                "condition": cost.condition,
                "spreadPips": cost.spread_pips,
                "spreadSource": cost.spread_source,
                "proxy": cost.proxy,
                "fellBackTo": cost.fell_back_to,
            })
        };
        // The newest quote is what a market order fills at; the tick bus may
        // have moved on since this broker last saw it.
        if let Some(tick) = state.ticks().latest(&symbol) {
            broker.set_time(tick.ts);
            broker.set_freshness_time(state.clock_now());
            broker.on_tick_at(&symbol, tick.bid, tick.ask, tick.ts);
        }
        match crate::lab::check(&lab, &broker, &intent, state.clock_now()) {
            Ok(()) => {
                let result = broker.place(account, &intent, body.idempotency_key.trim());
                let events = broker.events();
                (Some(result), events, broker.clone(), None, cost_used)
            }
            Err(breach) => (None, Vec::new(), broker.clone(), Some(breach), cost_used),
        }
    };

    // A breached limit is a refusal, not a crash: a drawdown breach pauses the
    // account and keeps the reason, every other one only refuses this order.
    let Some(result) = result else {
        let breach = breach.expect("a missing result is a breach");
        if breach.pause {
            crate::lab::pause(&state.pool, account, &breach).await?;
            // A paused account keeps no working order: `paper::tick` fills a
            // resting order without seeing the row's status.
            let working = snapshot.orders(account);
            let (events, paused) = {
                let mut broker = cell.lock().await;
                for order in &working {
                    let _ = broker.cancel(account, &order.id);
                }
                (broker.events(), broker.clone())
            };
            store
                .save(account, &paused)
                .await
                .map_err(ApiError::internal)?;
            paper::deliver(state, account, &paused, &events).await;
        }
        log_as(
            state,
            user_id,
            actor,
            "trade.place",
            account,
            json!({
                "symbol": symbol,
                "lots": body.lots,
                "key": body.idempotency_key,
                "limit": breach.limit,
            }),
            "refused",
        )
        .await;
        return Err(crate::lab::api(&breach));
    };

    let ack = match result {
        Ok(ack) => ack,
        Err(error) => {
            log_as(
                state,
                user_id,
                actor,
                "trade.place",
                account,
                json!({ "symbol": symbol, "lots": body.lots, "key": body.idempotency_key }),
                "refused",
            )
            .await;
            return Err(broker_error(error));
        }
    };
    store
        .save(account, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(state, account, &snapshot, &events).await;

    if let Some(plan) = plan {
        let fill = events.iter().find_map(|event| match event {
            oc_core::broker::BrokerEvent::Filled {
                position_id: Some(position_id),
                price,
                ..
            } => Some((position_id.clone(), *price)),
            _ => None,
        });
        if let Some((position_id, price)) = fill {
            let trade_id: Option<String> = sqlx::query_scalar(
                "SELECT id FROM trades WHERE account_id = ? AND external_ref = ?",
            )
            .bind(account)
            .bind(&position_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
            if let Some(trade_id) = trade_id {
                let side = match body.side {
                    Side::Buy => PlanSide::Long,
                    Side::Sell => PlanSide::Short,
                };
                let manager = crate::manager::start(
                    &trade_id,
                    &plan,
                    side,
                    price,
                    body.stop.expect("validated above"),
                    body.lots,
                    crate::manager::sizing_spec(spec, crate::paper::lot_rules(state, &symbol)),
                );
                crate::manager::attach(
                    state,
                    account,
                    &trade_id,
                    &position_id,
                    body.plan.as_ref().expect("plan present"),
                    &manager,
                )
                .await
                .map_err(ApiError::internal)?;
            }
        } else {
            tracing::warn!(%account, "plan given for an order that did not fill");
        }
    }

    log_as(
        state,
        user_id,
        actor,
        "trade.place",
        account,
        json!({
            "symbol": symbol,
            "lots": body.lots,
            "key": body.idempotency_key,
            "order": ack.order_id,
            "client": client,
            "cost": cost_used,
        }),
        "ok",
    )
    .await;
    Ok(json!({ "order": ack, "cost": cost_used }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub stop: Option<f64>,
    #[serde(default)]
    pub take: Option<f64>,
    #[serde(default)]
    pub lots: Option<f64>,
}

/// `PATCH /api/trading/orders/{id}`: a price, a stop, a take or the lots of a
/// working order, and the stop/take of an open position.
pub async fn modify(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    policy: Option<Extension<TokenPolicy>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let policy = policy.as_ref().map(|Extension(policy)| policy);
    authorize(&state, auth, &headers, None).await?;
    let account = header_account(&headers)?;
    agent_api_gate(&state, auth, &account).await?;

    let (store, cell) = cell(&state, &account).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let (result, events, snapshot) = {
        let mut broker = cell.lock().await;
        broker.set_freshness_time(state.clock_now());
        // Read under the lock for the same reason as `place` (52.5).
        let lab = crate::lab::account(
            &state.pool,
            Some(crate::auth::acting_user(&state, auth).await?),
            &account,
        )
        .await?;
        let symbol = broker
            .orders(&account)
            .into_iter()
            .find(|order| order.id == id)
            .map(|order| order.symbol)
            .or_else(|| {
                broker
                    .positions(&account)
                    .into_iter()
                    .find(|position| position.id == id)
                    .map(|position| position.symbol)
            });
        if let Some(symbol) = &symbol {
            enforce(policy, symbol, body.lots.unwrap_or(0.0))?;
            // 70.16: `modify` gets the same spec, grid and margin gate as
            // `place`, so a size or price the venue would refuse is refused
            // here too. 70.20: a missing spec is the same named refusal as
            // `place`, never a skipped gate.
            let spec = crate::paper::symbol_spec(&state, symbol)
                .ok_or_else(|| bad(format!("no contract spec for {symbol}")))?;
            let rules = crate::paper::lot_rules(&state, symbol);
            broker.set_symbol_spec(symbol, spec);
            broker.set_execution_spec(
                symbol,
                oc_core::broker::ExecutionSpec {
                    tick_size: spec.tick_size,
                    tick_value: spec.tick_value,
                    contract_size: spec.contract_size,
                    lot_step: rules.lot_step,
                    min_lot: rules.min_lot,
                    max_lot: rules.max_lot,
                    min_stop: rules.min_stop,
                },
            );
            broker.set_leverage(lab.leverage);
            crate::paper::feed_conversions(
                &state,
                &mut broker,
                &account,
                &[symbol.clone()],
                conversion_ttl,
            );
        }
        // A modify can raise a working order past `maxLots`; the same check
        // that guards `place` runs on the patched size (52.1).
        crate::lab::status(&lab).map_err(|breach| crate::lab::api(&breach))?;
        if let (Some(symbol), Some(lots)) = (&symbol, body.lots) {
            crate::lab::check_intent(&lab, symbol, lots, state.clock_now())
                .map_err(|breach| crate::lab::api(&breach))?;
        }
        let patch = OrderPatch {
            price: body.price,
            stop: body.stop,
            take: body.take,
            lots: body.lots,
        };
        let result = broker.modify(&account, &id, &patch);
        (result, broker.events(), broker.clone())
    };
    if let Err(error) = result {
        log(
            &state,
            auth,
            "trade.modify",
            &account,
            json!({ "id": id }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    store
        .save(&account, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(&state, &account, &snapshot, &events).await;
    log(
        &state,
        auth,
        "trade.modify",
        &account,
        json!({ "id": id, "stop": body.stop, "take": body.take, "lots": body.lots }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/trading/orders/{id}`: cancel a working order.
pub async fn cancel(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    authorize(&state, auth, &headers, None).await?;
    let account = header_account(&headers)?;
    agent_api_gate(&state, auth, &account).await?;

    let (store, cell) = cell(&state, &account).await?;
    let (result, events, snapshot) = {
        let mut broker = cell.lock().await;
        let result = broker.cancel(&account, &id);
        (result, broker.events(), broker.clone())
    };
    if let Err(error) = result {
        log(
            &state,
            auth,
            "trade.cancel",
            &account,
            json!({ "id": id }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    store
        .save(&account, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(&state, &account, &snapshot, &events).await;
    log(
        &state,
        auth,
        "trade.cancel",
        &account,
        json!({ "id": id }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseBody {
    #[serde(default)]
    pub lots: Option<f64>,
}

/// `POST /api/trading/positions/{id}/close {lots?}`; without `lots` the whole
/// position closes.
pub async fn close(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    policy: Option<Extension<TokenPolicy>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CloseBody>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let policy = policy.as_ref().map(|Extension(policy)| policy);
    authorize(&state, auth, &headers, None).await?;
    let account = header_account(&headers)?;
    agent_api_gate(&state, auth, &account).await?;

    let (store, cell) = cell(&state, &account).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let (result, events, snapshot, lots, fallback) = {
        let mut broker = cell.lock().await;
        broker.set_freshness_time(state.clock_now());
        let position = broker
            .positions(&account)
            .into_iter()
            .find(|position| position.id == id);
        let Some(position) = position else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such position",
            ));
        };
        let lots = body.lots.unwrap_or(position.lots);
        enforce(policy, &position.symbol, lots)?;
        // 56.15: a broker state written before the swap profiles existed has
        // `swap: None`, which would charge an index or crypto position the
        // forex default. The instrument list knows the class, so refresh the
        // spec; only when even that is missing is the charge a real fallback,
        // and then the close names it.
        let known = paper::symbol_spec(&state, &position.symbol);
        let fallback = known.is_none() && !broker.has_swap_profile(&position.symbol);
        if fallback {
            tracing::warn!(
                code = oc_core::broker::SWAP_PROFILE_DEFAULT,
                symbol = %position.symbol,
                "no swap profile or contract spec; financing charged as forex"
            );
        }
        if let Some(spec) = known {
            broker.set_symbol_spec(&position.symbol, spec);
        }
        crate::paper::feed_conversions(
            &state,
            &mut broker,
            &account,
            &[position.symbol.clone()],
            conversion_ttl,
        );
        let result = broker.close(
            &account,
            &PartClose {
                position_id: id.clone(),
                lots,
            },
        );
        (result, broker.events(), broker.clone(), lots, fallback)
    };
    if let Err(error) = result {
        log(
            &state,
            auth,
            "trade.close",
            &account,
            json!({ "id": id, "lots": lots }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    store
        .save(&account, &snapshot)
        .await
        .map_err(ApiError::internal)?;
    paper::deliver(&state, &account, &snapshot, &events).await;
    log(
        &state,
        auth,
        "trade.close",
        &account,
        json!({ "id": id, "lots": lots, "swapFallback": fallback }),
        "ok",
    )
    .await;
    let mut body = json!({ "ok": true, "lots": lots });
    if fallback {
        // The close's own note, the same shape the lab and agent routes use.
        body["note"] = json!(oc_core::broker::SWAP_PROFILE_DEFAULT);
    }
    Ok(Json(body))
}

/// `GET /api/trading/manager`: the active managed trades.
pub async fn manager(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let Some(auth) = auth.as_ref().map(|Extension(info)| info) else {
        return Err(ApiError::unauthorized());
    };
    if auth.is_network() {
        return Err(forbidden(
            "open_network",
            "open-network access never trades",
        ));
    }
    if trading::kill_switch(&state).await? {
        return Err(forbidden("kill_switch", "the kill switch is on"));
    }
    Ok(Json(
        crate::manager::active(
            &state,
            Some(crate::auth::acting_user(&state, Some(auth)).await?),
        )
        .await
        .map_err(ApiError::internal)?,
    ))
}

pub async fn positions(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    authorize(&state, auth, &headers, Some(&id)).await?;
    let (_store, cell) = cell(&state, &id).await?;
    let broker = cell.lock().await;
    Ok(Json(json!({ "positions": broker.positions(&id) })))
}

/// 51.7: drafts are the owner's surface end to end. A bearer token may trade
/// under 51.6, but it may not see, confirm or reject its own draft — that would
/// be the human gate approving itself.
fn session_only(auth: Option<&AuthInfo>) -> Result<(), ApiError> {
    match auth {
        Some(info) if info.is_session() => Ok(()),
        // 51.12: the same refusal the route table gives before the handler:
        // the draft's human gate is never an agent, whatever its scope.
        _ => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "session_required",
            "only a password session may use this route",
        )),
    }
}

pub async fn drafts(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    Ok(Json(crate::agent_trade::list(&state, Some(user_id)).await?))
}

/// The draft's account must be the one `X-OCD-Account` names, so a paper
/// header cannot unlock a live draft's PIN check by accident.
async fn draft_for_owner(
    state: &AppState,
    auth: Option<&AuthInfo>,
    headers: &HeaderMap,
    id: &str,
) -> Result<(), ApiError> {
    session_only(auth)?;
    authorize(state, auth, headers, None).await?;
    let account = header_account(headers)?;
    match crate::agent_trade::draft_account(state, id).await? {
        Some(owner) if owner == account => Ok(()),
        Some(_) => Err(bad("`X-OCD-Account` must name the draft's account")),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such draft",
        )),
    }
}

pub async fn confirm_draft(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    draft_for_owner(&state, auth, &headers, &id).await?;
    Ok(Json(
        crate::agent_trade::owner_confirm(
            &state,
            Some(crate::auth::acting_user(&state, auth).await?),
            &id,
            &audit::actor(auth),
            "terminal",
        )
        .await?,
    ))
}

pub async fn reject_draft(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    draft_for_owner(&state, auth, &headers, &id).await?;
    Ok(Json(
        crate::agent_trade::owner_reject(
            &state,
            Some(crate::auth::acting_user(&state, auth).await?),
            &id,
            &audit::actor(auth),
            "terminal",
        )
        .await?,
    ))
}

pub async fn orders(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    authorize(&state, auth, &headers, Some(&id)).await?;
    let (_store, cell) = cell(&state, &id).await?;
    let broker = cell.lock().await;
    Ok(Json(json!({ "orders": broker.orders(&id) })))
}

pub async fn balance(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    authorize(&state, auth, &headers, Some(&id)).await?;
    let (_store, cell) = cell(&state, &id).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let mut broker = cell.lock().await;
    broker.set_freshness_time(state.clock_now());
    broker.set_conversion_ttl(conversion_ttl);
    Ok(Json(json!({ "balance": broker.balance(&id) })))
}

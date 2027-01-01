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

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use oc_core::{
    broker::{
        Balance, BrokerAdapter, BrokerError, BrokerEvent, OrderIntent, OrderPatch, OrderStatus,
        OrderType, PaperBroker, PartClose, Side,
    },
    journal::SymbolSpec,
    tradeplan::{PlanSide, TradePlan},
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::{
    accounts::{self, StoredAccount},
    api_tokens::TokenPolicy,
    audit,
    auth::{ApiError, AuthInfo},
    broker::BrokerStore,
    ctrader, paper, trading, AppState,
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

/// 77.1: every broker write action carries an idempotency key of at most 50
/// characters, in the JSON body when the route has one, else in the header.
fn action_key(body: Option<&str>, headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let header = headers
        .get("x-idempotency-key")
        .and_then(|value| value.to_str().ok());
    let Some(raw) = body.or(header) else {
        return Ok(None);
    };
    let key = raw.trim();
    if key.is_empty() {
        return Err(bad("`idempotencyKey` must not be empty"));
    }
    if key.chars().count() > 50 {
        return Err(bad("`idempotencyKey` must be at most 50 characters"));
    }
    Ok(Some(key.to_owned()))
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
    if trading::kill_switch(state, auth.user_id()).await? {
        return Err(forbidden("kill_switch", "the kill switch is on"));
    }
    // Nothing is at stake on a simulator: no PIN, no idle timeout. The
    // exemption comes from the adapter, not from the account label: a `paper`
    // label over a real adapter still needs the unlock, and a bearer token is
    // not exempt either (72.1).
    if !simulated(state, &platform, &account, secret_id.as_deref()).await?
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
    // 72.1: the built-in cTrader adapter is a real venue adapter, never a
    // simulator, whatever factory a test installed.
    if platform == "ctrader" {
        return Ok(false);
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

/// `auto` may run on paper/lab or a demo adapter. cTrader demo accounts are
/// real venue adapters for the unlock guard (`simulated` stays false), but the
/// owner may still grant an API token `auto` on a demo account; live cTrader
/// and live factory adapters never qualify. Exposure caps remain unmeasurable
/// and are refused separately by `guard_caps`.
pub(crate) async fn auto_simulated(
    state: &AppState,
    platform: &str,
    account: &str,
    secret_id: Option<&str>,
) -> Result<bool, ApiError> {
    if simulated(state, platform, account, secret_id).await? {
        return Ok(true);
    }
    if platform != "ctrader" {
        return Ok(false);
    }
    let account = accounts::require(&state.pool, None, account).await?;
    let Some(fields) = accounts::credential_fields(state, &account).await else {
        return Ok(false);
    };
    Ok(ctrader::Credentials::from_fields(&fields)
        .map(|credentials| credentials.environment == ctrader::Env::Demo)
        .unwrap_or(false))
}

fn enforce(policy: Option<&TokenPolicy>, symbol: &str, lots: f64) -> Result<(), ApiError> {
    let Some(policy) = policy else {
        return Ok(());
    };
    let wanted = oc_core::broker::canonical_pair(symbol);
    if !policy
        .symbols
        .iter()
        .any(|allowed| oc_core::broker::canonical_pair(allowed) == wanted)
    {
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
        BrokerError::NotSupported => ApiError::new(
            StatusCode::BAD_REQUEST,
            "capability_not_supported",
            "the broker does not support this action",
        ),
        BrokerError::Rejected(reason) => bad(reason),
        BrokerError::ReadOnly(reason) => {
            ApiError::new(StatusCode::FORBIDDEN, "live_read_only", reason)
        }
        BrokerError::Auth(reason) => ApiError::new(StatusCode::FORBIDDEN, "broker_auth", reason),
        BrokerError::ProtocolVersionMismatch { expected, got } => ApiError::new(
            StatusCode::BAD_GATEWAY,
            "protocol_version_mismatch",
            format!("the gateway speaks protocol v{got}, this build needs v{expected}"),
        ),
        BrokerError::EnvironmentMismatch { label, environment } => ApiError::new(
            StatusCode::BAD_GATEWAY,
            "environment_mismatch",
            format!("the account label says {label} but the gateway says {environment}"),
        ),
        BrokerError::UnknownOutcome(reason) => ApiError::new(
            StatusCode::CONFLICT,
            "unknown_outcome",
            format!("{reason}; check the account before retrying"),
        ),
    }
}

/// One venue adapter and what the routes need to call it: the venue's own
/// account id (the stored row is a UUID) and the contract specs the venue
/// reported (72.1).
pub(crate) struct AdapterEntry {
    pub(crate) adapter: Box<dyn BrokerAdapter>,
    pub(crate) venue_account: String,
    pub(crate) specs: HashMap<String, SymbolSpec>,
}

/// The live adapters of the trade routes, one per stored account id. Keeping
/// the adapter alive is what preserves its snapshot and idempotency table
/// between HTTP calls.
#[derive(Clone, Default)]
pub(crate) struct AdapterDesk {
    inner: Arc<StdMutex<HashMap<String, Arc<StdMutex<AdapterEntry>>>>>,
    unavailable: Arc<StdMutex<HashMap<String, String>>>,
}

impl AdapterDesk {
    fn get(&self, id: &str) -> Option<Arc<StdMutex<AdapterEntry>>> {
        self.inner
            .lock()
            .expect("adapter desk lock")
            .get(id)
            .cloned()
    }

    /// 74.4: read an already-open adapter without opening a new connection.
    pub(crate) fn peek(&self, id: &str) -> Option<Arc<StdMutex<AdapterEntry>>> {
        self.get(id)
    }

    fn put_if_absent(&self, id: &str, entry: AdapterEntry) -> Arc<StdMutex<AdapterEntry>> {
        let mut map = self.inner.lock().expect("adapter desk lock");
        if let Some(existing) = map.get(id) {
            return existing.clone();
        }
        let cell = Arc::new(StdMutex::new(entry));
        map.insert(id.to_owned(), cell.clone());
        self.unavailable
            .lock()
            .expect("adapter desk lock")
            .remove(id);
        cell
    }

    /// Drop a cached adapter when the account's credential, platform, mode or
    /// login changed, or the account is gone. Token-only refreshes written by
    /// the adapter itself call `store_fields`, not this.
    pub(crate) fn forget(&self, id: &str) {
        self.inner.lock().expect("adapter desk lock").remove(id);
        self.unavailable
            .lock()
            .expect("adapter desk lock")
            .remove(id);
    }

    pub(crate) fn unavailable(&self, id: &str) -> Option<String> {
        self.unavailable
            .lock()
            .expect("adapter desk lock")
            .get(id)
            .cloned()
    }

    fn mark_unavailable(&self, id: &str, message: String) {
        let mut map = self.unavailable.lock().expect("adapter desk lock");
        if !map.contains_key(id) {
            tracing::warn!(account = %id, error = %message, "57.2: no readable adapter");
            map.insert(id.to_owned(), message);
        }
    }
}

async fn account_platform(state: &AppState, account: &str) -> Result<String, ApiError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT platform FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    row.map(|(platform,)| platform)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such account"))
}

fn capability_not_supported(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "capability_not_supported", message)
}

/// The account's adapter, built once and kept for the life of the process. A
/// cTrader account uses the built-in adapter; anything else asks the test
/// factory seam (39.2).
pub(crate) async fn ensure_adapter(
    state: &AppState,
    account_id: &str,
) -> Result<Arc<StdMutex<AdapterEntry>>, ApiError> {
    if let Some(cell) = state.broker_adapters().get(account_id) {
        return Ok(cell);
    }
    if let Some(message) = state.broker_adapters().unavailable(account_id) {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "adapter_unavailable",
            message,
        ));
    }
    let account = accounts::require(&state.pool, None, account_id).await?;
    let opened = match account.platform.as_str() {
        "ctrader" => open_ctrader(state, &account).await,
        "mt5" => open_gateway(state, &account).await,
        _ => open_factory(state, &account).await,
    };
    let entry = match opened {
        Ok(entry) => entry,
        Err(error) => {
            let (_, message, _) = error.parts();
            state
                .broker_adapters()
                .mark_unavailable(account_id, message.to_owned());
            return Err(error);
        }
    };
    Ok(state.broker_adapters().put_if_absent(account_id, entry))
}

async fn open_ctrader(state: &AppState, account: &StoredAccount) -> Result<AdapterEntry, ApiError> {
    let fields = accounts::credential_fields(state, account)
        .await
        .ok_or_else(|| bad("this account has no usable cTrader credential"))?;
    let credentials = ctrader::Credentials::from_fields(&fields).map_err(bad)?;
    let url = state.ctrader_url(credentials.environment);

    let saving_state = state.clone();
    let saving_id = account.id.clone();
    let save: ctrader::SaveTokens = Arc::new(move |tokens, expires_at| {
        let state = saving_state.clone();
        let account_id = saving_id.clone();
        Box::pin(async move {
            let current = accounts::require(&state.pool, None, &account_id)
                .await
                .map_err(|error| error.to_string())?;
            let mut fields = accounts::credential_fields(&state, &current)
                .await
                .ok_or_else(|| "the cTrader credential is gone".to_owned())?;
            fields.insert("access_token".to_owned(), json!(tokens.access_token));
            fields.insert("refresh_token".to_owned(), json!(tokens.refresh_token));
            if let Some(expires_at) = expires_at {
                fields.insert("expires_at".to_owned(), json!(expires_at));
            }
            accounts::store_fields(&state, current.user_id, &account_id, fields)
                .await
                .map_err(|error| error.to_string())
        })
    });

    let route = crate::net::route(state, Some(&account.id)).await;
    let broker = crate::ctrader_broker::CtraderBroker::open(
        &url,
        &credentials,
        "ctrader:",
        &route,
        Some(save),
        Some(crate::ctrader_broker::UnknownStore::new(
            state.pool.clone(),
            account.id.clone(),
        )),
    )
    .await
    .map_err(broker_error)?;
    let venue_account = broker.venue_account_id();
    let specs = broker.symbol_specs();
    Ok(AdapterEntry {
        adapter: Box::new(broker),
        venue_account,
        specs,
    })
}

const GATEWAY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 72.3: the `mt5` platform label builds the gateway adapter from the
/// encrypted `{url, token, account}` credential. The token is only sent in
/// the `hello` frame; the stored account UUID keys unresolved orders.
async fn open_gateway(state: &AppState, account: &StoredAccount) -> Result<AdapterEntry, ApiError> {
    let fields = accounts::credential_fields(state, account)
        .await
        .ok_or_else(|| bad("this account has no usable gateway credential"))?;
    let credentials =
        crate::gateway_broker::GatewayCredentials::from_fields(&fields).map_err(bad)?;
    let route = crate::net::route(state, Some(&account.id)).await;
    let broker = crate::gateway_broker::GatewayBroker::open_with_nets(
        &credentials,
        &route,
        GATEWAY_TIMEOUT,
        &account.mode,
        Some(crate::ctrader_broker::UnknownStore::new(
            state.pool.clone(),
            account.id.clone(),
        )),
        &state.gateway_plain_nets,
    )
    .await
    .map_err(broker_error)?;
    let venue_account = broker.venue_account_id();
    let specs = broker.symbol_specs();
    Ok(AdapterEntry {
        adapter: Box::new(broker),
        venue_account,
        specs,
    })
}

async fn open_factory(state: &AppState, account: &StoredAccount) -> Result<AdapterEntry, ApiError> {
    let secret_id = account.secret_id.clone().ok_or_else(|| {
        bad(format!(
            "no adapter for platform {:?} yet",
            account.platform
        ))
    })?;
    let store = state
        .secrets()
        .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
    let credential = store
        .get(account.user_id, &secret_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| bad("the stored credential is gone"))?;
    let factory = state.adapters().ok_or_else(|| {
        bad(format!(
            "no adapter for platform {:?} yet",
            account.platform
        ))
    })?;
    let adapter = factory(&account.platform, &credential).map_err(bad)?;
    let venue_account = adapter
        .accounts()
        .first()
        .map(|row| row.id.clone())
        .unwrap_or_else(|| account.id.clone());
    Ok(AdapterEntry {
        adapter,
        venue_account,
        specs: HashMap::new(),
    })
}

/// Run one synchronous trait call on the blocking pool, never on the async
/// reactor: the cTrader adapter blocks on its own runtime.
pub(crate) async fn adapter_call<T: Send + 'static>(
    entry: &Arc<StdMutex<AdapterEntry>>,
    call: impl FnOnce(&mut AdapterEntry) -> T + Send + 'static,
) -> Result<T, ApiError> {
    let entry = entry.clone();
    tokio::task::spawn_blocking(move || {
        let mut guard = entry.lock().expect("adapter lock");
        call(&mut guard)
    })
    .await
    .map_err(|error| ApiError::internal(format!("adapter task failed: {error}")))
}

/// Journal and announce an adapter call's events; the specs come from the
/// venue's own symbol list, never the paper broker.
pub(crate) async fn deliver_adapter(
    state: &AppState,
    account: &str,
    entry: &Arc<StdMutex<AdapterEntry>>,
    events: &[BrokerEvent],
    balance: Option<Balance>,
) {
    let mut specs = adapter_call(entry, |entry| entry.specs.clone())
        .await
        .unwrap_or_default();
    for event in events {
        if let BrokerEvent::Filled { symbol, .. } = event {
            if !specs.contains_key(symbol) {
                if let Some(spec) = paper::symbol_spec(state, symbol) {
                    specs.insert(symbol.clone(), spec);
                }
            }
        }
    }
    paper::deliver_specs(state, account, &specs, balance, events, "adapter").await;
}

fn canonical_symbol(platform: &str, raw: &str) -> String {
    let raw = raw.trim();
    if platform == "ctrader" {
        format!(
            "ctrader:{}",
            crate::ctrader_broker::CtraderBroker::venue_symbol(raw)
        )
    } else {
        raw.to_uppercase()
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

/// 78.2: the active replay session of a lab account, when it has one. Orders
/// and closes then use the replay cursor's time and revealed price instead of
/// the live tick bus.
struct ActiveReplay {
    cursor_ts: i64,
    last_price: Option<f64>,
}

async fn active_replay(state: &AppState, account: &str) -> Result<Option<ActiveReplay>, ApiError> {
    let row: Option<(Option<i64>, Option<f64>)> = sqlx::query_as(
        "SELECT cursor_ts, last_price FROM replay_sessions          WHERE account_id = ? AND status = 'active' ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(row.map(|(cursor_ts, last_price)| ActiveReplay {
        cursor_ts: cursor_ts.unwrap_or_else(crate::now_seconds),
        last_price,
    }))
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
    /// 72.2: acknowledge that an earlier order on this symbol has an unknown
    /// outcome and the trader still wants to place another one.
    #[serde(default)]
    pub confirm_unknown: bool,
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

    if auth.and_then(AuthInfo::token_id).is_some() && body.confirm_unknown {
        return Err(crate::agent_trade::human_confirmation_required());
    }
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
    let platform = account_platform(state, account).await?;
    if platform == "paper" {
        return submit_paper(state, user_id, account, body, actor, policy, client).await;
    }
    submit_adapter(
        state, user_id, account, &platform, body, actor, policy, client,
    )
    .await
}

/// 72.1: a venue adapter order goes through the same scope, mode, account
/// switch, PIN, kill switch and audit gates as paper; only the broker differs.
#[allow(clippy::too_many_arguments)]
async fn submit_adapter(
    state: &AppState,
    user_id: Option<i64>,
    account: &str,
    platform: &str,
    body: PlaceBody,
    actor: &str,
    policy: Option<&TokenPolicy>,
    client: &str,
) -> Result<Value, ApiError> {
    let symbol = canonical_symbol(platform, &body.symbol);
    if symbol.is_empty() || symbol == "ctrader:" {
        return Err(bad("`symbol` is required"));
    }
    if body.idempotency_key.trim().is_empty() {
        return Err(bad("`idempotencyKey` is required"));
    }
    if !body.lots.is_finite() || body.lots <= 0.0 {
        return Err(bad("`lots` must be positive"));
    }
    if body.plan.is_some() {
        return Err(bad("a managed plan needs the paper broker"));
    }
    enforce(policy, &symbol, body.lots)?;
    let lab = crate::lab::account(&state.pool, user_id, account).await?;
    crate::lab::status(&lab).map_err(|breach| crate::lab::api(&breach))?;
    crate::lab::check_intent(&lab, &symbol, body.lots, state.clock_now())
        .map_err(|breach| crate::lab::api(&breach))?;

    let intent = OrderIntent {
        symbol: symbol.clone(),
        side: body.side,
        kind: body.kind,
        lots: body.lots,
        price: body.price,
        stop: body.stop,
        take: body.take,
    };
    let key = body.idempotency_key.trim().to_owned();
    let entry = ensure_adapter(state, account).await?;
    ensure_writable(&entry).await?;
    if !body.confirm_unknown {
        let wanted = oc_core::broker::canonical_pair(&symbol);
        let check_key = key.clone();
        let pending = adapter_call(&entry, move |entry| {
            let venue = entry.venue_account.clone();
            entry.adapter.orders(&venue).into_iter().find(|order| {
                order.status == OrderStatus::Unknown
                    && order.idempotency_key != check_key
                    && oc_core::broker::canonical_pair(&order.symbol) == wanted
            })
        })
        .await?;
        if let Some(order) = pending {
            log_as(
                state,
                user_id,
                actor,
                "trade.place",
                account,
                json!({ "symbol": symbol, "lots": body.lots, "key": body.idempotency_key, "unknown": order.idempotency_key }),
                "refused",
            )
            .await;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "unknown_order_pending",
                format!(
                    "an earlier order for {} has an unknown outcome; confirm before placing another",
                    symbol
                ),
            ));
        }
    }
    let call_intent = intent.clone();
    let call_key = key.clone();
    let (result, events, balance) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let result = entry.adapter.place(&venue, &call_intent, &call_key);
        let events = entry.adapter.events();
        let balance = entry.adapter.balance(&venue);
        (result, events, balance)
    })
    .await?;
    let ack = match result {
        Ok(ack) => ack,
        Err(error) => {
            deliver_adapter(state, account, &entry, &events, balance).await;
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
    deliver_adapter(state, account, &entry, &events, balance).await;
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
            "cost": Value::Null,
        }),
        "ok",
    )
    .await;
    Ok(json!({ "order": ack, "cost": Value::Null }))
}

async fn submit_paper(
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
    let replay = active_replay(state, account).await?;
    if replay
        .as_ref()
        .is_some_and(|session| session.last_price.is_none())
    {
        return Err(bad("replay has not revealed a price yet"));
    }
    if !body.confirm_unknown {
        let wanted = oc_core::broker::canonical_pair(&symbol);
        let pending = {
            let broker = cell.lock().await;
            broker.orders(account).into_iter().find(|order| {
                order.status == OrderStatus::Unknown
                    && order.idempotency_key != body.idempotency_key.trim()
                    && oc_core::broker::canonical_pair(&order.symbol) == wanted
            })
        };
        if let Some(order) = pending {
            log_as(
                state,
                user_id,
                actor,
                "trade.place",
                account,
                json!({ "symbol": symbol, "lots": body.lots, "key": body.idempotency_key, "unknown": order.idempotency_key }),
                "refused",
            )
            .await;
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "unknown_order_pending",
                format!(
                    "an earlier order for {symbol} has an unknown outcome; confirm before placing another"
                ),
            ));
        }
    }
    let conversion_ttl = crate::liveness::conversion_ttl(state).await;
    let clock = replay
        .as_ref()
        .map(|session| session.cursor_ts)
        .unwrap_or_else(|| state.clock_now());
    let (result, events, snapshot, breach, cost_used) = {
        let mut broker = cell.lock().await;
        // 70.20: a dead feed must not look fresh because no tick moved the
        // broker's clock; requests measure quote age against wall time. In a
        // replay the cursor's own time is the clock.
        broker.set_freshness_time(clock);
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
        if replay.is_none() {
            crate::paper::feed_conversions(
                state,
                &mut broker,
                account,
                std::slice::from_ref(&symbol),
                conversion_ttl,
            );
        }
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
            let now = clock;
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
        // have moved on since this broker last saw it. During replay the only
        // quote that exists is the cursor's revealed price.
        if let Some(session) = &replay {
            let price = session.last_price.expect("checked above");
            broker.set_time(session.cursor_ts);
            broker.set_freshness_time(session.cursor_ts);
            broker.on_tick_at(&symbol, price, price, session.cursor_ts);
        } else if let Some(tick) = state.ticks().latest(&symbol) {
            broker.set_time(tick.ts);
            broker.set_freshness_time(state.clock_now());
            broker.on_tick_at(&symbol, tick.bid, tick.ask, tick.ts);
        }
        match crate::lab::check(&lab, &broker, &intent, clock) {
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
            // 72.2: an unknown outcome is durable, not lost with the error; a
            // rejection event is journaled too.
            store
                .save(account, &snapshot)
                .await
                .map_err(ApiError::internal)?;
            paper::deliver(state, account, &snapshot, &events).await;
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
    /// 77.1: at most 50 characters; logged with the audit row.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Explicit removal of a stop/take; JSON `null` cannot mean clear with a
    /// plain Option because absent and null deserialize the same way.
    #[serde(default)]
    pub clear_stop: bool,
    #[serde(default)]
    pub clear_take: bool,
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
    let key = action_key(body.idempotency_key.as_deref(), &headers)?;
    if account_platform(&state, &account).await? != "paper" {
        return modify_adapter(&state, auth, policy, &account, id, body, key.as_deref()).await;
    }

    let (store, cell) = cell(&state, &account).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let replay = active_replay(&state, &account).await?;
    let clock = replay
        .as_ref()
        .map(|session| session.cursor_ts)
        .unwrap_or_else(|| state.clock_now());
    let (result, events, snapshot) = {
        let mut broker = cell.lock().await;
        broker.set_freshness_time(clock);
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
            if replay.is_none() {
                crate::paper::feed_conversions(
                    &state,
                    &mut broker,
                    &account,
                    std::slice::from_ref(symbol),
                    conversion_ttl,
                );
            }
        }
        // A modify can raise a working order past `maxLots`; the same check
        // that guards `place` runs on the patched size (52.1).
        crate::lab::status(&lab).map_err(|breach| crate::lab::api(&breach))?;
        if let (Some(symbol), Some(lots)) = (&symbol, body.lots) {
            crate::lab::check_intent(&lab, symbol, lots, clock)
                .map_err(|breach| crate::lab::api(&breach))?;
        }
        if let Some(session) = &replay {
            broker.set_time(session.cursor_ts);
        }
        let patch = OrderPatch {
            price: body.price,
            stop: body.stop,
            take: body.take,
            lots: body.lots,
            clear_stop: body.clear_stop,
            clear_take: body.clear_take,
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
            json!({ "id": id, "key": key }),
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
    if let Some(position) = snapshot
        .positions(&account)
        .into_iter()
        .find(|row| row.id == id)
    {
        let mut journal = crate::journal::JournalService::new(state.pool.clone());
        if let Some(spec) = crate::paper::symbol_spec(&state, &position.symbol) {
            journal.set_spec(&position.symbol, spec);
            if let Err(error) = journal
                .set_protection(&account, &position.id, position.stop, position.take)
                .await
            {
                tracing::warn!(%account, %error, "trade modification could not reach the journal");
            }
        }
    }
    log(
        &state,
        auth,
        "trade.modify",
        &account,
        json!({ "id": id, "stop": body.stop, "take": body.take, "lots": body.lots, "key": key }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /api/trading/orders/{id}`: cancel a working order.
pub async fn cancel(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    policy: Option<Extension<TokenPolicy>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let policy = policy.as_ref().map(|Extension(policy)| policy);
    authorize(&state, auth, &headers, None).await?;
    let account = header_account(&headers)?;
    agent_api_gate(&state, auth, &account).await?;
    let key = action_key(None, &headers)?;
    if account_platform(&state, &account).await? != "paper" {
        return cancel_adapter(&state, auth, policy, &account, id, key.as_deref()).await;
    }

    let (store, cell) = cell(&state, &account).await?;
    let replay = active_replay(&state, &account).await?;
    let (result, events, snapshot) = {
        let mut broker = cell.lock().await;
        if let Some(session) = &replay {
            broker.set_time(session.cursor_ts);
        }
        let result = broker.cancel(&account, &id);
        (result, broker.events(), broker.clone())
    };
    if let Err(error) = result {
        log(
            &state,
            auth,
            "trade.cancel",
            &account,
            json!({ "id": id, "key": key }),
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
        json!({ "id": id, "key": key }),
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
    /// 77.1: at most 50 characters; logged with the audit row.
    #[serde(default)]
    pub idempotency_key: Option<String>,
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
    let key = action_key(body.idempotency_key.as_deref(), &headers)?;
    if account_platform(&state, &account).await? != "paper" {
        return close_adapter(&state, auth, policy, &account, id, body, key.as_deref()).await;
    }

    let (store, cell) = cell(&state, &account).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let replay = active_replay(&state, &account).await?;
    let (result, events, snapshot, lots, fallback) = {
        let mut broker = cell.lock().await;
        broker.set_freshness_time(
            replay
                .as_ref()
                .map(|session| session.cursor_ts)
                .unwrap_or_else(|| state.clock_now()),
        );
        if let Some(session) = &replay {
            if let Some(price) = session.last_price {
                broker.set_time(session.cursor_ts);
                if let Some(position) = broker
                    .positions(&account)
                    .into_iter()
                    .find(|position| position.id == id)
                {
                    broker.on_tick_at(&position.symbol, price, price, session.cursor_ts);
                }
            }
        }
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
        if replay.is_none() {
            crate::paper::feed_conversions(
                &state,
                &mut broker,
                &account,
                std::slice::from_ref(&position.symbol),
                conversion_ttl,
            );
        }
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
            json!({ "id": id, "lots": lots, "key": key }),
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
        json!({ "id": id, "lots": lots, "swapFallback": fallback, "key": key }),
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

/// A live-capable adapter declared read-only in its capabilities is refused
/// before any write reaches the wire (72.1 review).
async fn ensure_writable(entry: &Arc<StdMutex<AdapterEntry>>) -> Result<(), ApiError> {
    let caps = adapter_call(entry, |entry| entry.adapter.capabilities()).await?;
    if caps.read_only {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "live_read_only",
            "a live account stays read-only until 57.7",
        ));
    }
    Ok(())
}

/// Agent caps and token policy for an adapter write. A token caller already
/// passed `agent_api_gate` (mode `auto`); this applies the rest of its caps.
pub(crate) async fn token_caps(
    state: &AppState,
    auth: Option<&AuthInfo>,
    account: &str,
    symbol: &str,
    lots: f64,
) -> Result<(), ApiError> {
    let Some(id) = auth.and_then(AuthInfo::token_id) else {
        return Ok(());
    };
    let row = crate::api_tokens::by_id(state, id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let policy = crate::agent_trade::policy(state, &row, account).await?;
    crate::agent_trade::guard_caps(state, &row, account, &policy, "auto", symbol, lots).await
}

fn positive(name: &str, value: f64) -> Result<(), ApiError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(bad(format!("`{name}` must be positive")));
    }
    Ok(())
}

/// 72.1: modify through a venue adapter, with the same token and capability
/// gates as paper and the events delivered to the journal. The snapshot is the
/// adapter's own, never a paper book.
async fn modify_adapter(
    state: &AppState,
    auth: Option<&AuthInfo>,
    policy: Option<&TokenPolicy>,
    account: &str,
    id: String,
    body: PatchBody,
    key: Option<&str>,
) -> Result<Json<Value>, ApiError> {
    for (name, value) in [
        ("price", body.price),
        ("stop", body.stop),
        ("take", body.take),
        ("lots", body.lots),
    ] {
        if let Some(value) = value {
            positive(name, value)?;
        }
    }
    let entry = ensure_adapter(state, account).await?;
    ensure_writable(&entry).await?;
    let lookup_id = id.clone();
    let (caps, symbol) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let caps = entry.adapter.capabilities();
        let symbol = entry
            .adapter
            .orders(&venue)
            .into_iter()
            .find(|order| order.id == lookup_id)
            .map(|order| order.symbol)
            .or_else(|| {
                entry
                    .adapter
                    .positions(&venue)
                    .into_iter()
                    .find(|position| position.id == lookup_id)
                    .map(|position| position.symbol)
            });
        (caps, symbol)
    })
    .await?;
    if (body.stop.is_some() || body.take.is_some()) && !caps.modify_sl_tp {
        log(
            state,
            auth,
            "trade.modify",
            account,
            json!({ "id": id, "key": key }),
            "refused",
        )
        .await;
        return Err(capability_not_supported(
            "the broker cannot modify stops or takes",
        ));
    }
    if let Some(symbol) = &symbol {
        enforce(policy, symbol, body.lots.unwrap_or(0.0))?;
        token_caps(state, auth, account, symbol, body.lots.unwrap_or(0.0)).await?;
    }
    let user_id = crate::auth::acting_user(state, auth).await?;
    let lab = crate::lab::account(&state.pool, Some(user_id), account).await?;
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
        clear_stop: body.clear_stop,
        clear_take: body.clear_take,
    };
    let call_id = id.clone();
    let (result, events, balance) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let result = entry.adapter.modify(&venue, &call_id, &patch);
        let events = entry.adapter.events();
        let balance = entry.adapter.balance(&venue);
        (result, events, balance)
    })
    .await?;
    deliver_adapter(state, account, &entry, &events, balance).await;
    if let Err(error) = result {
        log(
            state,
            auth,
            "trade.modify",
            account,
            json!({ "id": id, "key": key }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    log(
        state,
        auth,
        "trade.modify",
        account,
        json!({ "id": id, "stop": body.stop, "take": body.take, "lots": body.lots, "key": key }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// 72.1: cancel a working order on a venue adapter.
async fn cancel_adapter(
    state: &AppState,
    auth: Option<&AuthInfo>,
    policy: Option<&TokenPolicy>,
    account: &str,
    id: String,
    key: Option<&str>,
) -> Result<Json<Value>, ApiError> {
    let entry = ensure_adapter(state, account).await?;
    ensure_writable(&entry).await?;
    let lookup_id = id.clone();
    let symbol = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        entry
            .adapter
            .orders(&venue)
            .into_iter()
            .find(|order| order.id == lookup_id)
            .map(|order| order.symbol)
    })
    .await?;
    if let Some(symbol) = &symbol {
        enforce(policy, symbol, 0.0)?;
        token_caps(state, auth, account, symbol, 0.0).await?;
    }
    let call_id = id.clone();
    let (result, events, balance) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let result = entry.adapter.cancel(&venue, &call_id);
        let events = entry.adapter.events();
        let balance = entry.adapter.balance(&venue);
        (result, events, balance)
    })
    .await?;
    deliver_adapter(state, account, &entry, &events, balance).await;
    if let Err(error) = result {
        log(
            state,
            auth,
            "trade.cancel",
            account,
            json!({ "id": id, "key": key }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    log(
        state,
        auth,
        "trade.cancel",
        account,
        json!({ "id": id, "key": key }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

/// 72.1: close (or partially close) a position on a venue adapter. A partial
/// close needs the capability; without it the route refuses before the wire.
async fn close_adapter(
    state: &AppState,
    auth: Option<&AuthInfo>,
    policy: Option<&TokenPolicy>,
    account: &str,
    id: String,
    body: CloseBody,
    key: Option<&str>,
) -> Result<Json<Value>, ApiError> {
    let entry = ensure_adapter(state, account).await?;
    ensure_writable(&entry).await?;
    let lookup_id = id.clone();
    let (caps, position) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let caps = entry.adapter.capabilities();
        let position = entry
            .adapter
            .positions(&venue)
            .into_iter()
            .find(|position| position.id == lookup_id);
        (caps, position)
    })
    .await?;
    let Some(position) = position else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such position",
        ));
    };
    let lots = body.lots.unwrap_or(position.lots);
    positive("lots", lots)?;
    enforce(policy, &position.symbol, lots)?;
    token_caps(state, auth, account, &position.symbol, lots).await?;
    if lots > position.lots + 1e-9 {
        return Err(broker_error(BrokerError::TooLarge));
    }
    if lots < position.lots - 1e-9 && !caps.partial_close {
        log(
            state,
            auth,
            "trade.close",
            account,
            json!({ "id": id, "lots": lots, "key": key }),
            "refused",
        )
        .await;
        return Err(capability_not_supported(
            "the broker cannot close a part of a position",
        ));
    }
    let part = PartClose {
        position_id: id.clone(),
        lots,
    };
    let (result, events, balance) = adapter_call(&entry, move |entry| {
        let venue = entry.venue_account.clone();
        let result = entry.adapter.close(&venue, &part);
        let events = entry.adapter.events();
        let balance = entry.adapter.balance(&venue);
        (result, events, balance)
    })
    .await?;
    deliver_adapter(state, account, &entry, &events, balance).await;
    if let Err(error) = result {
        log(
            state,
            auth,
            "trade.close",
            account,
            json!({ "id": id, "lots": lots, "key": key }),
            "refused",
        )
        .await;
        return Err(broker_error(error));
    }
    log(
        state,
        auth,
        "trade.close",
        account,
        json!({ "id": id, "lots": lots, "key": key }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true, "lots": lots })))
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
    let user_id = crate::auth::acting_user(&state, Some(auth)).await?;
    if trading::kill_switch(&state, Some(user_id)).await? {
        return Err(forbidden("kill_switch", "the kill switch is on"));
    }
    Ok(Json(
        crate::manager::active(&state, Some(user_id))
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
    if account_platform(&state, &id).await? != "paper" {
        let entry = ensure_adapter(&state, &id).await?;
        let positions = adapter_call(&entry, |entry| {
            let venue = entry.venue_account.clone();
            entry.adapter.positions(&venue)
        })
        .await?;
        return Ok(Json(json!({ "positions": positions })));
    }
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

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmDraftBody {
    /// 72.2: the owner explicitly confirms a new order while an earlier one on
    /// the same symbol has an unknown outcome. Agents and tokens cannot set it.
    #[serde(default)]
    pub confirm_unknown: bool,
}

pub async fn confirm_draft(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    payload: Option<Json<ConfirmDraftBody>>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    draft_for_owner(&state, auth, &headers, &id).await?;
    let confirm_unknown = payload
        .map(|Json(body)| body.confirm_unknown)
        .unwrap_or(false);
    Ok(Json(
        crate::agent_trade::owner_confirm(
            &state,
            Some(crate::auth::acting_user(&state, auth).await?),
            &id,
            &audit::actor(auth),
            "terminal",
            confirm_unknown,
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
    if account_platform(&state, &id).await? != "paper" {
        let entry = ensure_adapter(&state, &id).await?;
        let orders = adapter_call(&entry, |entry| {
            let venue = entry.venue_account.clone();
            entry.adapter.orders(&venue)
        })
        .await?;
        return Ok(Json(json!({ "orders": orders })));
    }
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
    if account_platform(&state, &id).await? != "paper" {
        let entry = ensure_adapter(&state, &id).await?;
        let balance = adapter_call(&entry, |entry| {
            let venue = entry.venue_account.clone();
            entry.adapter.balance(&venue)
        })
        .await?;
        return Ok(Json(json!({ "balance": balance })));
    }
    let (_store, cell) = cell(&state, &id).await?;
    let conversion_ttl = crate::liveness::conversion_ttl(&state).await;
    let mut broker = cell.lock().await;
    broker.set_freshness_time(state.clock_now());
    broker.set_conversion_ttl(conversion_ttl);
    Ok(Json(json!({ "balance": broker.balance(&id) })))
}

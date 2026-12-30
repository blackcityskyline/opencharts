//! Scoped API tokens (docs/ROADMAP.md → 39.5).
//!
//! A token is `ocd_` plus 32 random bytes in hex. Only its SHA-256 is stored,
//! so a database copy cannot be replayed; the plaintext is returned once, at
//! creation, and never by a list. Scopes are `read`, `journal` and `trade`.
//!
//! `require` runs on every protected route (after the session check). A bearer
//! token authenticates the request instead of a cookie, and the route class
//! decides the scope: reads need `read`, kv writes need `journal`, everything
//! else — trading and future order routes — needs `trade`. A `trade` token is
//! still subject to the kill switch and the target account's `trading_enabled`.
//!
//! Tokens are created only while trading is unlocked, so a stolen session
//! cookie alone cannot mint one.

use axum::{
    extract::{MatchedPath, Path, Request, State},
    http::{HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    now_seconds, trading, AppState,
};

/// The scopes; anything else is a 400. `admin` is the backup route (53.1).
pub const SCOPES: [&str; 6] = ["read", "journal", "trade", "admin", "ui", "spend"];
/// A token with no explicit scopes can read and write the journal only.
const DEFAULT_SCOPES: [&str; 2] = ["read", "journal"];

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn forbidden(code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, message)
}

/// One row for a refusal that already took a quota slot (51.12). The actor is
/// the agent, so a spent quota is visible in the audit log, not only in the
/// token's counters.
async fn refuse_call(
    state: &AppState,
    token: &TokenRow,
    method: &Method,
    path: &str,
    scope: &str,
    error: ApiError,
) -> Response {
    let (code, _, _) = error.parts();
    if let Err(write) = audit::record_for(
        &state.pool,
        token.user_id,
        &crate::agents::actor(&token.id),
        "api.call",
        None,
        json!({ "method": method.as_str(), "path": path, "scope": scope, "refused": code }),
        "refused",
    )
    .await
    {
        tracing::warn!("audit write failed for api.call: {write}");
    }
    error.into_response()
}

fn unauthorized() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_token",
        "the API token is unknown or revoked",
    )
}

pub(crate) fn hash_of(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn random_hex<const N: usize>() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0_u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(crate) struct TokenRow {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) prefix: String,
    pub(crate) scopes: Vec<String>,
    max_lots: Option<f64>,
    symbols: Vec<String>,
    created_at: i64,
    pub(crate) last_used_at: Option<i64>,
    /// 52.6: the cap on this token's active lab accounts.
    pub(crate) max_lab_accounts: i64,
    /// 51.5: the agent description and its limits.
    pub(crate) kind: String,
    pub(crate) allowed_accounts: Vec<String>,
    pub(crate) rate_limit_per_minute: i64,
    pub(crate) daily_quota: i64,
    pub(crate) calls_day: Option<String>,
    pub(crate) calls_today: i64,
    /// 69.3: the user who minted (and owns) this token.
    pub(crate) user_id: Option<i64>,
}

impl TokenRow {
    /// 44.2's limits, for a path that has no `TokenPolicy` extension (MCP).
    pub(crate) fn max_lots(&self) -> Option<f64> {
        self.max_lots
    }

    pub(crate) fn symbols(&self) -> Vec<String> {
        self.symbols.clone()
    }
}

type Row = (
    String,
    String,
    String,
    String,
    Option<f64>,
    String,
    i64,
    Option<i64>,
    i64,
    String,
    String,
    i64,
    i64,
    Option<String>,
    i64,
    Option<i64>,
);

const COLUMNS: &str = "id, label, prefix, scopes, max_lots, symbols, created_at, last_used_at, max_lab_accounts, kind, allowed_accounts, rate_limit_per_minute, daily_quota, calls_day, calls_today, user_id";

/// 51.6: the row of a bearer token already admitted by `require`, so a
/// trading route can read its `agent_modes` row.
pub(crate) async fn by_id(state: &AppState, id: &str) -> Result<Option<TokenRow>, ApiError> {
    let row: Option<Row> =
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM api_tokens WHERE id = ?"))
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    Ok(row.map(row_of))
}

fn row_of(row: Row) -> TokenRow {
    TokenRow {
        id: row.0,
        label: row.1,
        prefix: row.2,
        scopes: serde_json::from_str(&row.3).unwrap_or_default(),
        max_lots: row.4,
        symbols: serde_json::from_str(&row.5).unwrap_or_default(),
        created_at: row.6,
        last_used_at: row.7,
        max_lab_accounts: row.8,
        kind: row.9,
        allowed_accounts: serde_json::from_str(&row.10).unwrap_or_default(),
        rate_limit_per_minute: row.11,
        daily_quota: row.12,
        calls_day: row.13,
        calls_today: row.14,
        user_id: row.15,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    pub id: String,
    pub label: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub max_lots: Option<f64>,
    pub symbols: Vec<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub max_lab_accounts: i64,
    /// 51.5 — the agent view: kind, visibility, limits, today's usage and its
    /// most recent calls. `allowed_accounts` empty means every account.
    pub kind: String,
    pub allowed_accounts: Vec<String>,
    pub rate_limit_per_minute: i64,
    pub daily_quota: i64,
    pub calls_today: i64,
    pub recent_calls: Vec<Value>,
    /// 51.8 — the per-account trading modes this agent holds. Empty for a
    /// token that never trades.
    pub modes: Vec<Value>,
}

impl From<TokenRow> for TokenView {
    fn from(row: TokenRow) -> Self {
        let today = row
            .calls_day
            .as_deref()
            .is_some_and(|day| day == crate::agents::utc_day(now_seconds()));
        TokenView {
            id: row.id,
            label: row.label,
            prefix: row.prefix,
            scopes: row.scopes,
            max_lots: row.max_lots,
            symbols: row.symbols,
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            max_lab_accounts: row.max_lab_accounts,
            kind: row.kind,
            allowed_accounts: row.allowed_accounts,
            rate_limit_per_minute: row.rate_limit_per_minute,
            daily_quota: row.daily_quota,
            calls_today: if today { row.calls_today } else { 0 },
            recent_calls: Vec::new(),
            modes: Vec::new(),
        }
    }
}

/// What the route handlers need to enforce beyond the route-wide scope: a
/// `trade` token's own limits (44.2).
#[derive(Clone, Debug)]
pub struct TokenPolicy {
    pub max_lots: Option<f64>,
    pub symbols: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub label: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub max_lots: Option<f64>,
    #[serde(default)]
    pub symbols: Vec<String>,
    /// 51.5 — the agent description; defaults keep every old client working.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub allowed_accounts: Vec<String>,
    #[serde(default)]
    pub rate_limit_per_minute: Option<i64>,
    #[serde(default)]
    pub daily_quota: Option<i64>,
    /// 51.8 — written to `agent_modes` for every `allowedAccounts` entry.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub max_open_lots: Option<f64>,
    #[serde(default)]
    pub max_loss_per_day: Option<f64>,
    #[serde(default)]
    pub max_orders_per_hour: Option<i64>,
}

pub(crate) async fn session_only(auth: Option<&AuthInfo>) -> Result<(), ApiError> {
    if auth.is_some_and(AuthInfo::is_session) {
        Ok(())
    } else {
        Err(forbidden(
            "session_required",
            "only a password session may manage tokens",
        ))
    }
}

/// The session user managing tokens (69.3): his tokens, and no one else's.
async fn manager_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// `GET /api/api-tokens`: metadata only, never the value or its hash.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<TokenView>>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info)).await?;
    let user_id = manager_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM api_tokens WHERE user_id = ? ORDER BY created_at, id"
    ))
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let mut views: Vec<TokenView> = rows.into_iter().map(|row| row_of(row).into()).collect();
    // A handful of agents with five rows each: one query per agent is fine and
    // keeps the audit table's shape out of the token query (51.5).
    for view in &mut views {
        view.recent_calls = crate::agents::recent_calls(&state.pool, &view.id, 5)
            .await
            .map_err(ApiError::internal)?;
        view.modes = crate::agent_trade::modes_of(&state.pool, &view.id)
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(Json(views))
}

/// `POST /api/api-tokens`: the one response that carries the plaintext.
pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    session_only(auth).await?;
    let user_id = manager_user(&state, auth).await?;
    if !trading::is_unlocked(&state, auth.and_then(AuthInfo::user_id), &headers).await? {
        return Err(forbidden(
            "locked",
            "unlock trading before creating an API token",
        ));
    }
    if body.label.trim().is_empty() {
        return Err(bad("`label` is required"));
    }
    let scopes = if body.scopes.is_empty() {
        DEFAULT_SCOPES.map(str::to_owned).to_vec()
    } else {
        body.scopes.clone()
    };
    if let Some(unknown) = scopes
        .iter()
        .find(|scope| !SCOPES.contains(&scope.as_str()))
    {
        return Err(bad(format!("unknown scope {unknown:?}")));
    }
    // `agent_modes` has a (token, account) primary key: a repeated id would
    // make the second insert fail after the token already existed.
    let mut accounts = body.allowed_accounts.clone();
    accounts.sort();
    accounts.dedup();
    let kind = body.kind.as_deref().unwrap_or("assistant");
    if !crate::agents::KINDS.contains(&kind) {
        return Err(bad(format!(
            "unknown kind {kind:?}; expected one of {}",
            crate::agents::KINDS.join(", ")
        )));
    }
    let rate_limit_per_minute = body.rate_limit_per_minute.unwrap_or(0);
    let daily_quota = body.daily_quota.unwrap_or(0);
    if rate_limit_per_minute < 0 || daily_quota < 0 {
        return Err(bad(
            "`rateLimitPerMinute` and `dailyQuota` cannot be negative",
        ));
    }
    for id in &accounts {
        // 51.5: only a configured account can be handed to another agent; a
        // lab account belongs to its own token and is never listable here.
        let owner: Option<Option<String>> =
            sqlx::query_scalar("SELECT lab_owner FROM accounts WHERE id = ? AND user_id = ?")
                .bind(id)
                .bind(user_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        match owner {
            None => return Err(bad(format!("unknown account {id:?}"))),
            Some(Some(_)) => {
                return Err(bad(format!(
                    "{id:?} is a lab account; it belongs to the agent that created it"
                )))
            }
            Some(None) => {}
        }
    }
    if scopes.iter().any(|scope| scope == "trade") {
        if !body.max_lots.is_some_and(|lots| lots > 0.0) {
            return Err(bad("a `trade` token requires `maxLots` above zero"));
        }
        if body.symbols.is_empty() {
            return Err(bad("a `trade` token requires an allowed-symbols list"));
        }
    }
    // 51.8: the creator also writes the 51.6 trading mode and caps. A mode is
    // per account, so the owner must name the accounts it applies to.
    let mode = body.mode.as_deref().unwrap_or("none");
    if !crate::agent_trade::MODES.contains(&mode) {
        return Err(bad(format!(
            "unknown mode {mode:?}; expected one of {}",
            crate::agent_trade::MODES.join(", ")
        )));
    }
    for (name, value) in [
        ("maxOpenLots", body.max_open_lots),
        ("maxLossPerDay", body.max_loss_per_day),
    ] {
        if value.is_some_and(|value| value < 0.0) {
            return Err(bad(format!("`{name}` cannot be negative")));
        }
    }
    if body.max_orders_per_hour.is_some_and(|value| value < 0) {
        return Err(bad("`maxOrdersPerHour` cannot be negative"));
    }
    if mode != "none" && !scopes.iter().any(|scope| scope == "trade") {
        return Err(bad("a trading mode needs the `trade` scope"));
    }
    if mode != "none" && accounts.is_empty() {
        return Err(bad(
            "a trading mode needs `allowedAccounts`: it applies per account",
        ));
    }
    if mode == "auto" {
        for id in &accounts {
            let row: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT platform, secret_id FROM accounts WHERE id = ? AND user_id = ?",
            )
            .bind(id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
            let Some((platform, secret)) = row else {
                return Err(bad(format!("unknown account {id:?}")));
            };
            if !crate::trading_api::simulated(&state, &platform, id, secret.as_deref()).await? {
                return Err(bad(format!(
                    "{id:?} is not a simulated account; `auto` is for paper and lab only"
                )));
            }
        }
    }

    let secret = random_hex::<32>().map_err(ApiError::internal)?;
    let plaintext = format!("ocd_{secret}");
    let hash = hash_of(&plaintext);
    let id = random_hex::<8>().map_err(ApiError::internal)?;
    let prefix = format!("ocd_{}", &secret[..8]);
    // The token and its grants land together or not at all: a failed insert
    // must not leave a token whose plaintext the owner never saw.
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, max_lots, symbols, created_at, \
         kind, allowed_accounts, rate_limit_per_minute, daily_quota, user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(body.label.trim())
    .bind(&prefix)
    .bind(&hash)
    .bind(serde_json::to_string(&scopes).expect("scopes serialise"))
    .bind(body.max_lots)
    .bind(serde_json::to_string(&body.symbols).expect("symbols serialise"))
    .bind(now_seconds())
    .bind(kind)
    .bind(serde_json::to_string(&accounts).expect("accounts serialise"))
    .bind(rate_limit_per_minute)
    .bind(daily_quota)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    if mode != "none" {
        for account in &accounts {
            sqlx::query(
                "INSERT INTO agent_modes (token_id, account_id, mode, max_lots_per_order, \
                 max_open_lots, symbols, max_loss_per_day, max_orders_per_hour, created_at, \
                 updated_at, user_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(account)
            .bind(mode)
            .bind(body.max_lots)
            .bind(body.max_open_lots)
            .bind(serde_json::to_string(&body.symbols).expect("symbols serialise"))
            .bind(body.max_loss_per_day)
            .bind(body.max_orders_per_hour)
            .bind(now_seconds())
            .bind(now_seconds())
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
        }
    }
    tx.commit().await.map_err(ApiError::internal)?;

    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        "token.create",
        None,
        json!({
            "label": body.label,
            "scopes": scopes,
            "kind": kind,
            "allowedAccounts": accounts,
            "rateLimitPerMinute": rate_limit_per_minute,
            "dailyQuota": daily_quota,
            "mode": mode,
            "maxOpenLots": (mode != "none").then_some(body.max_open_lots).flatten(),
            "maxLossPerDay": (mode != "none").then_some(body.max_loss_per_day).flatten(),
            "maxOrdersPerHour": (mode != "none").then_some(body.max_orders_per_hour).flatten(),
        }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for token.create: {error}");
    }

    let stored =
        sqlx::query_as::<_, Row>(&format!("SELECT {COLUMNS} FROM api_tokens WHERE id = ?"))
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let mut view = TokenView::from(row_of(stored));
    if mode != "none" {
        view.modes = accounts
            .iter()
            .map(|account| json!({ "accountId": account, "mode": mode, "uiMoney": false }))
            .collect();
    }
    Ok(Json(json!({
        "token": plaintext,
        "tokenInfo": view,
    })))
}

/// Delete the rows a revoked token leaves behind. Shared by the HTTP revoke
/// route and `ocd reset-pin` (74.7); the caller removes the token row and, in
/// the server process, revokes its live MCP resources.
pub(crate) async fn revoke_cleanup(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    for statement in [
        "DELETE FROM agent_modes WHERE token_id = ?",
        "DELETE FROM order_drafts WHERE token_id = ?",
        "DELETE FROM agent_acceptances WHERE token_id = ?",
    ] {
        sqlx::query(statement).bind(id).execute(pool).await?;
    }
    sqlx::query("DELETE FROM script_apply_requests WHERE requested_by = ?")
        .bind(crate::agents::actor(id))
        .execute(pool)
        .await?;
    Ok(())
}

/// `DELETE /api/api-tokens/{id}`: revocation. The row is removed, so any later
/// use is an unknown token.
pub async fn revoke(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    session_only(auth).await?;
    let user_id = manager_user(&state, auth).await?;
    let result = sqlx::query("DELETE FROM api_tokens WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if result.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such token",
        ));
    }
    // 51.6: a revoked agent leaves no half-live trading permission behind. Its
    // drafts cannot be confirmed later by the owner either — the agent that
    // proposed them is gone.
    state.resources.revoke(&id);
    revoke_cleanup(&state.pool, &id)
        .await
        .map_err(ApiError::internal)?;
    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        "token.revoke",
        None,
        json!({ "id": id }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for token.revoke: {error}");
    }
    Ok(Json(json!({ "ok": true })))
}

/// The scope a route class needs. Reads are `read`; kv writes are `journal`;
/// everything else (trading, order routes to come) is `trade`. `path` is the
/// route inside the `/api` nest, so it starts with `/kv`, not `/api/kv`.
pub fn required_scope(method: &Method, path: &str) -> &'static str {
    if path.starts_with("/trading") {
        "trade"
    } else if path.starts_with("/backtest") {
        // A backtest touches no account: it is a compute job, so a read token
        // may start it and the trading gate (kill switch, chosen account) does
        // not apply. It is still a write, hence `journal` for the POST/DELETE.
        if *method == Method::GET || *method == Method::HEAD {
            "read"
        } else {
            "journal"
        }
    } else if path.starts_with("/journal") {
        // Reading needs `read` or `journal`; writing needs `journal`.
        if *method == Method::GET || *method == Method::HEAD {
            "journal:read"
        } else {
            "journal"
        }
    } else if path.starts_with("/admin") {
        "admin"
    } else if path.starts_with("/stats") {
        // `POST /stats/query` only reads the archive.
        "read"
    } else if *method == Method::GET || *method == Method::HEAD {
        "read"
    } else if path == "/kv/oc_watch" || path == "/kv/oc_proxy" {
        // 53.5: the heartbeat URL and the silence window are an admin setting,
        // not something a journal token minted for a phone may repoint. 66.2:
        // neither is the connection route of every unrouted feed: that moves
        // the box's exit address, exactly what `/api/proxies` refuses a token.
        "admin"
    } else if path.starts_with("/settings") {
        // 69.4: a synced document is user data like kv; reads need `read`,
        // writes need `journal`, exactly like `/kv`.
        if *method == Method::GET || *method == Method::HEAD {
            "read"
        } else {
            "journal"
        }
    } else if path.starts_with("/history") {
        // 65.3a: history reads need `read`; jobs need `journal`. A paid pull
        // additionally checks `spend` inside the handler.
        if *method == Method::GET || *method == Method::HEAD {
            "read"
        } else {
            "journal"
        }
    } else if path == "/alerts/preview" {
        // 64.6: preview reads the archive only; it never creates an alert.
        "read"
    } else if path.starts_with("/scripts") {
        // 73.1: same split as settings — reading needs `read`, writes `journal`.
        if *method == Method::GET || *method == Method::HEAD {
            "read"
        } else {
            "journal"
        }
    } else if path.starts_with("/kv") {
        "journal"
    } else {
        "trade"
    }
}

/// The token behind a `Bearer` header, or `None` when there is none. The MCP
/// endpoint (48.3) authenticates separately from `require`, because its scope
/// depends on the tool and not on the route, so the lookup lives here.
pub(crate) async fn bearer_token(
    pool: &SqlitePool,
    headers: &HeaderMap,
) -> Result<Option<TokenRow>, ApiError> {
    let Some(plaintext) = crate::auth::authorization_bearer(headers)? else {
        return Ok(None);
    };
    let token = lookup(pool, &hash_of(&plaintext))
        .await
        .map_err(ApiError::internal)?;
    if let Some(token) = &token {
        sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now_seconds())
            .bind(&token.id)
            .execute(pool)
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(token)
}

async fn lookup(pool: &SqlitePool, hash: &str) -> Result<Option<TokenRow>, sqlx::Error> {
    // A disabled user's tokens end with the account, as `auth::session_valid`
    // already does for cookies (70.3). A token with no user row stays valid
    // the same way a legacy session does.
    let row: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM api_tokens WHERE hash = ? \
         AND COALESCE((SELECT disabled FROM users WHERE id = api_tokens.user_id), 0) <> 1"
    ))
    .bind(hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(row_of))
}

/// Route-wide middleware. No bearer header: a cookie session continues
/// untouched. A bearer header must name a live token whose scope covers the
/// route; a `trade` token additionally needs the kill switch off and a
/// trading-enabled account in `X-OCD-Account`.
pub async fn require(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let plaintext = match crate::auth::authorization_bearer(request.headers()) {
        Ok(Some(plaintext)) => plaintext,
        Ok(None) => return next.run(request).await,
        Err(error) => return error.into_response(),
    };
    let token = match lookup(&state.pool, &hash_of(&plaintext)).await {
        Ok(Some(token)) => token,
        Ok(None) => return unauthorized().into_response(),
        Err(error) => return ApiError::internal(error).into_response(),
    };
    // 51.12: the table in `openapi` says how the route is gated. A token may
    // not use a route that is meant for the owner at the keyboard, whatever
    // scope it carries. Checked after the lookup, so a revoked token is told
    // `invalid_token` and learns nothing about the route class.
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let access = matched
        .as_deref()
        .and_then(|path| crate::openapi::access_of(request.method(), path));
    if matches!(
        access,
        Some(crate::openapi::Access::OwnerSession | crate::openapi::Access::OwnerOnly)
    ) {
        return forbidden(
            "session_required",
            "only a password session may use this route",
        )
        .into_response();
    }
    let scope = required_scope(request.method(), request.uri().path());
    // Reading the journal is allowed with either scope; every other route
    // needs the scope it names.
    let held = |wanted: &str| token.scopes.iter().any(|scope| scope == wanted);
    let allowed = held(scope) || (scope == "journal:read" && (held("read") || held("journal")));
    if !allowed {
        return forbidden("scope", "the API token does not carry the required scope")
            .into_response();
    }
    // 51.5: the account allowlist is enforced by the MCP surface, which is the
    // one place account-scoped data is served. A restricted token is refused
    // here rather than silently reading every account through `/api`.
    if !token.allowed_accounts.is_empty() {
        return forbidden(
            "restricted_agent",
            "an account-restricted agent must use the MCP endpoint",
        )
        .into_response();
    }
    // The audit trail names the agent, not just "token" (51.5). The token's
    // owner rides along (69.3): scoped queries act for him, not for a global.
    request
        .extensions_mut()
        .insert(AuthInfo::api_token_named(token.id.clone()).with_user_id(token.user_id));
    // 51.12: every admitted call takes one slot of the token's per-minute
    // limit and daily quota, whichever REST route it is. Before this, only the
    // MCP surface counted.
    if let Err(error) = crate::agents::admit(&state, &token).await {
        return error.into_response();
    }
    // The nest strips `/api`; the log, nginx and the client all see it.
    let method = request.method().clone();
    let path = request
        .extensions()
        .get::<axum::extract::OriginalUri>()
        .map(|uri| uri.0.path().to_owned())
        .unwrap_or_else(|| request.uri().path().to_owned());
    let actor = crate::agents::actor(&token.id);
    if scope == "trade" {
        request.extensions_mut().insert(TokenPolicy {
            max_lots: token.max_lots,
            symbols: token.symbols.clone(),
        });
        // 51.12: a refusal here already took its quota slot, so it leaves a
        // row; otherwise a spent quota is the only trace an agent ever sees.
        match trading::kill_switch(&state, token.user_id).await {
            Ok(false) => {}
            Ok(true) => {
                return refuse_call(
                    &state,
                    &token,
                    &method,
                    &path,
                    scope,
                    forbidden("kill_switch", "the kill switch is on"),
                )
                .await;
            }
            Err(error) => return error.into_response(),
        }
        let account = request
            .headers()
            .get("x-ocd-account")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let Some(account) = account else {
            return refuse_call(
                &state,
                &token,
                &method,
                &path,
                scope,
                forbidden("account_required", "X-OCD-Account is required"),
            )
            .await;
        };
        match trading::account_enabled(&state, &account).await {
            Ok(true) => {}
            Ok(false) => {
                return refuse_call(
                    &state,
                    &token,
                    &method,
                    &path,
                    scope,
                    forbidden("account_disabled", "trading is disabled for this account"),
                )
                .await;
            }
            Err(error) => return error.into_response(),
        }
    }
    let now = now_seconds();
    if let Err(error) = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
        .bind(now)
        .bind(&token.id)
        .execute(&state.pool)
        .await
    {
        return ApiError::internal(error).into_response();
    }
    let response = next.run(request).await;
    // One row per admitted call, with the status the route returned (51.12).
    if let Err(error) = audit::record_for(
        &state.pool,
        token.user_id,
        &actor,
        "api.call",
        None,
        json!({ "method": method.as_str(), "path": path, "scope": scope }),
        if response.status().is_success() {
            "ok"
        } else {
            "error"
        },
    )
    .await
    {
        tracing::warn!("audit write failed for api.call: {error}");
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_route_class_picks_the_scope() {
        assert_eq!(required_scope(&Method::GET, "/me"), "read");
        assert_eq!(required_scope(&Method::GET, "/trading/state"), "trade");
        assert_eq!(
            required_scope(&Method::GET, "/journal/trades"),
            "journal:read"
        );
        assert_eq!(
            required_scope(&Method::PATCH, "/journal/trades/x"),
            "journal"
        );
        assert_eq!(required_scope(&Method::PUT, "/kv/x"), "journal");
        assert_eq!(required_scope(&Method::PUT, "/kv/oc_watch"), "admin");
        assert_eq!(required_scope(&Method::PUT, "/kv/oc_proxy"), "admin");
        assert_eq!(required_scope(&Method::DELETE, "/kv/x"), "journal");
        assert_eq!(required_scope(&Method::POST, "/accounts"), "trade");
    }

    #[test]
    fn a_token_is_high_entropy_and_its_hash_does_not_contain_it() {
        let secret = random_hex::<32>().expect("random");
        let plaintext = format!("ocd_{secret}");
        assert_eq!(plaintext.len(), 68);
        let hash = hash_of(&plaintext);
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains(secret.as_str()));
    }
}

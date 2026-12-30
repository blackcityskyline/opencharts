//! Trading unlock and the kill switch (docs/ROADMAP.md → 39.3).
//!
//! The PIN is argon2id; unlocking issues an opaque token in an httpOnly cookie
//! with an idle timeout (`OCD_TRADING_IDLE_SECS`, default 900 s). Every guarded
//! route — none yet, the middleware is the contract — needs all four:
//!
//! 1. an authenticated *session*, never an open-network client;
//! 2. a live, non-idle unlock token;
//! 3. the caller's own kill switch off;
//! 4. the account named by `X-OCD-Account` with `trading_enabled = 1`.
//!
//! `POST /api/trading/kill` needs only authentication: the point is that a
//! person at the keyboard can stop their trading without remembering the PIN.
//! It flips only the caller's switch and revokes only the caller's tokens;
//! `POST /api/trading/kill-all` is the explicit owner-only action that stops
//! every user and revokes every token. A successful unlock clears the caller's
//! switch again.

use std::net::SocketAddr;

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, SaltString},
    Argon2, PasswordVerifier,
};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    audit,
    auth::{self, ApiError, AuthInfo},
    now_seconds, AppState,
};

/// Best effort: a failed audit write is logged, never allowed to undo a
/// security action the owner asked for.
async fn log(state: &AppState, auth: Option<&AuthInfo>, action: &str, detail: Value, result: &str) {
    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        action,
        None,
        detail,
        result,
    )
    .await
    {
        tracing::warn!("audit write failed for {action}: {error}");
    }
}

// The cookie and the PIN rule are `oc_core::trading` (67.3): the browser's
// copy of the same contract. `COOKIE` is kept at its old public path.
pub use oc_core::trading::COOKIE;

/// Five wrong PINs inside ten minutes lock the address (39.3).
const PIN_WINDOW_SECONDS: i64 = 10 * 60;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn forbidden(code: &'static str, message: &'static str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, message)
}

fn trading_cookie(headers: &HeaderMap) -> Option<String> {
    oc_core::trading::trading_cookie(
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok()),
    )
}

fn pin_cookie(token: &str, max_age: i64) -> String {
    oc_core::trading::pin_cookie(token, max_age)
}

fn validate_pin(pin: &str) -> Result<(), ApiError> {
    oc_core::trading::validate_pin(pin).map_err(bad)
}

async fn hash(pin: String) -> Result<String, ApiError> {
    // Argon2id is deliberately expensive; keep it off the async workers.
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(pin.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)
}

async fn verify(pin: String, hash: String) -> Result<bool, ApiError> {
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(pin.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .map_err(ApiError::internal)
}

/// The PIN of one user (69.11). The box-wide singleton is gone: a second user
/// has none, which is what stops the owner's PIN from unlocking his money.
async fn pin_hash(state: &AppState, user_id: Option<i64>) -> Result<Option<String>, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(None);
    };
    sqlx::query_scalar("SELECT pin_hash FROM trading_pins WHERE user_id = ?")
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)
}

fn pin_failure_key(ip: std::net::IpAddr) -> String {
    format!("pin_failures:{ip}")
}

async fn pin_locked(state: &AppState, ip: std::net::IpAddr, now: i64) -> Result<bool, ApiError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM meta WHERE key = ?")
        .bind(pin_failure_key(ip))
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let Some((value,)) = row else {
        return Ok(false);
    };
    let parsed = value.split_once(':').and_then(|(started, count)| {
        Some((started.parse::<i64>().ok()?, count.parse::<u32>().ok()?))
    });
    Ok(parsed.is_some_and(|(started, count)| {
        now - started < PIN_WINDOW_SECONDS && count >= auth::MAX_FAILURES
    }))
}

async fn record_pin_failure(
    state: &AppState,
    ip: std::net::IpAddr,
    now: i64,
) -> Result<(), ApiError> {
    let key = pin_failure_key(ip);
    let previous: Option<(String,)> = sqlx::query_as("SELECT value FROM meta WHERE key = ?")
        .bind(&key)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let (started, count) = previous
        .and_then(|(value,)| {
            let (started, count) = value.split_once(':')?;
            Some((started.parse::<i64>().ok()?, count.parse::<u32>().ok()?))
        })
        .filter(|(started, _)| now - started < PIN_WINDOW_SECONDS)
        .unwrap_or((now, 0));
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES (?, ?) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )
    .bind(&key)
    .bind(format!("{started}:{}", count + 1))
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

async fn clear_pin_failure(state: &AppState, ip: std::net::IpAddr) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM meta WHERE key = ?")
        .bind(pin_failure_key(ip))
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(())
}

/// 51.9: verify the PIN for one owner action (enabling a live agent's money
/// commands) without issuing an unlock token. Throttled like `unlock`.
pub(crate) async fn check_pin(
    state: &AppState,
    ip: std::net::IpAddr,
    user_id: i64,
    pin: String,
) -> Result<(), ApiError> {
    let Some(existing) = pin_hash(state, Some(user_id)).await? else {
        return Err(bad("no PIN is set yet"));
    };
    let now = now_seconds();
    if pin_locked(state, ip, now).await? {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many wrong PINs, retry in ten minutes",
        ));
    }
    if !verify(pin, existing).await? {
        record_pin_failure(state, ip, now).await?;
        return Err(forbidden("wrong_pin", "wrong PIN"));
    }
    clear_pin_failure(state, ip).await?;
    Ok(())
}

/// `ocd reset-pin` (74.7): clear one user's PIN and unlocks, drop the
/// failed-PIN counter and revoke money-right agent tokens. Kill switch,
/// account modes and live read-only rules are left alone.
pub async fn reset_pin(pool: &sqlx::SqlitePool, user_id: i64) -> Result<usize, sqlx::Error> {
    sqlx::query("DELETE FROM trading_pins WHERE user_id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM unlock_tokens WHERE user_id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM meta WHERE key LIKE 'pin_failures:%'")
        .execute(pool)
        .await?;

    let tokens: Vec<(String, String)> =
        sqlx::query_as("SELECT id, scopes FROM api_tokens WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    let mut revoked = 0;
    for (id, scopes) in tokens {
        let scopes: Vec<String> = serde_json::from_str(&scopes).unwrap_or_default();
        let money_scope = scopes
            .iter()
            .any(|scope| scope == "trade" || scope == "spend");
        let money_mode: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM agent_modes WHERE token_id = ? \
             AND (mode != 'none' OR ui_money != 0) LIMIT 1",
        )
        .bind(&id)
        .fetch_optional(pool)
        .await?;
        if !money_scope && money_mode.is_none() {
            continue;
        }
        sqlx::query("DELETE FROM api_tokens WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .execute(pool)
            .await?;
        for statement in [
            "DELETE FROM agent_modes WHERE token_id = ?",
            "DELETE FROM order_drafts WHERE token_id = ?",
            "DELETE FROM agent_acceptances WHERE token_id = ?",
        ] {
            sqlx::query(statement).bind(&id).execute(pool).await?;
        }
        sqlx::query("DELETE FROM script_apply_requests WHERE requested_by = ?")
            .bind(crate::agents::actor(&id))
            .execute(pool)
            .await?;
        revoked += 1;
    }
    audit::record_for(
        pool,
        Some(user_id),
        "cli",
        "trading.pin_reset",
        None,
        json!({ "source": "cli", "tokensRevoked": revoked }),
        "ok",
    )
    .await?;
    Ok(revoked)
}

pub(crate) async fn kill_switch(state: &AppState, user_id: Option<i64>) -> Result<bool, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(false);
    };
    let value: Option<i64> =
        sqlx::query_scalar("SELECT kill_switch FROM trading_kill_switches WHERE user_id = ?")
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    Ok(value.unwrap_or(0) != 0)
}

async fn token_seen(
    state: &AppState,
    user_id: Option<i64>,
    token: &str,
) -> Result<Option<i64>, ApiError> {
    // A token belongs to exactly one user (70.18, batch B finding 5): `=` never
    // matches another user's row, and no row is written without an owner.
    sqlx::query_scalar("SELECT seen_at FROM unlock_tokens WHERE token = ? AND user_id = ?")
        .bind(token)
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)
}

pub(crate) async fn account_enabled(state: &AppState, id: &str) -> Result<bool, ApiError> {
    // Existence is all this guard needs; ownership was settled by the
    // account check in `authorize`/handler before the middleware ran.
    let enabled: Option<i64> =
        sqlx::query_scalar("SELECT trading_enabled FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    Ok(enabled == Some(1))
}

/// True when the request carries an unlock token that has not gone idle.
pub(crate) async fn is_unlocked(
    state: &AppState,
    user_id: Option<i64>,
    headers: &HeaderMap,
) -> Result<bool, ApiError> {
    let Some(token) = trading_cookie(headers) else {
        return Ok(false);
    };
    let now = now_seconds();
    Ok(token_seen(state, user_id, &token)
        .await?
        .is_some_and(|seen| now - seen <= state.trading_idle()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinBody {
    pub pin: String,
    /// Required only when a PIN already exists (a change).
    #[serde(default)]
    pub current_pin: Option<String>,
}

/// `POST /api/trading/pin`: first run sets the PIN; later runs change it and
/// must prove the current one. A session is required, never an open network.
pub async fn set_pin(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PinBody>,
) -> Result<Json<Value>, ApiError> {
    if !auth
        .as_ref()
        .is_some_and(|Extension(info)| info.is_session())
    {
        return Err(forbidden(
            "session_required",
            "only a password session may set the PIN",
        ));
    }
    validate_pin(&body.pin)?;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let existing = pin_hash(&state, Some(user_id)).await?;
    let current_pin_was_set = existing.is_some();
    if existing.is_some() {
        let Some(current) = body.current_pin else {
            return Err(bad(
                "the PIN is already set; send `currentPin` to change it",
            ));
        };
        // The same budget as `unlock`: a wrong current PIN counts against
        // the address, so the change route cannot be used to guess one.
        let ip = auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
        check_pin(&state, ip, user_id, current).await?;
    }
    let hashed = hash(body.pin).await?;
    sqlx::query(
        "INSERT INTO trading_pins (user_id, pin_hash, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT (user_id) DO UPDATE SET \
         pin_hash = excluded.pin_hash, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(hashed)
    .bind(now_seconds())
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "trading.pin",
        json!({ "changed": current_pin_was_set }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct UnlockBody {
    pub pin: String,
}

/// `POST /api/trading/unlock`: verify the PIN, issue an idle-limited token,
/// clear a kill switch. Session only; an open-network client can kill but
/// never unlock.
pub async fn unlock(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<UnlockBody>,
) -> Result<Response, ApiError> {
    if !auth
        .as_ref()
        .is_some_and(|Extension(info)| info.is_session())
    {
        return Err(forbidden(
            "session_required",
            "only a password session may unlock trading",
        ));
    }
    let pin_owner =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let ip = auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
    check_pin(&state, ip, pin_owner, body.pin).await?;
    let now = now_seconds();

    // The token belongs to the PIN's user, which `unlock` resolved above.
    let user_id = pin_owner;
    let token = new_token().map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO unlock_tokens (token, created_at, seen_at, user_id) VALUES (?, ?, ?, ?)",
    )
    .bind(&token)
    .bind(now)
    .bind(now)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    // The PIN holder is the one who may resume after their own panic stop.
    sqlx::query(
        "INSERT INTO trading_kill_switches (user_id, kill_switch, updated_at) VALUES (?, 0, ?) \
         ON CONFLICT(user_id) DO UPDATE SET kill_switch = 0, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "trading.unlock",
        json!({ "idleSecs": state.trading_idle() }),
        "ok",
    )
    .await;
    Ok((
        [(header::SET_COOKIE, pin_cookie(&token, state.trading_idle()))],
        Json(json!({ "ok": true, "idleSecs": state.trading_idle() })),
    )
        .into_response())
}

/// `POST /api/trading/lock`: drop this client's token.
pub async fn lock(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let user_id = crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info))
        .await
        .ok();
    if let Some(token) = trading_cookie(&headers) {
        sqlx::query("DELETE FROM unlock_tokens WHERE token = ? AND user_id = ?")
            .bind(token)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "trading.lock",
        json!({}),
        "ok",
    )
    .await;
    Ok((
        [(header::SET_COOKIE, pin_cookie("", 0))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

/// `POST /api/trading/kill`: stop this user's trading now. No PIN, no unlock
/// token; the session layer already proved the caller, and an open network
/// may use it. Other users' switches and tokens stay untouched.
pub async fn kill(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Response, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let now = now_seconds();
    sqlx::query(
        "INSERT INTO trading_kill_switches (user_id, kill_switch, updated_at) VALUES (?, 1, ?) \
         ON CONFLICT(user_id) DO UPDATE SET kill_switch = 1, updated_at = excluded.updated_at",
    )
    .bind(user_id)
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM unlock_tokens WHERE user_id = ?")
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    crate::scripts::disarm_user(&state, user_id)
        .await
        .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "trading.kill",
        json!({ "allUsers": false }),
        "ok",
    )
    .await;
    Ok((
        [(header::SET_COOKIE, pin_cookie("", 0))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

/// `POST /api/trading/kill-all`: the explicit owner-only action that stops
/// every user's trading and revokes every unlock token.
pub async fn kill_all(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Response, ApiError> {
    let now = now_seconds();
    sqlx::query(
        "INSERT INTO trading_kill_switches (user_id, kill_switch, updated_at) \
         SELECT id, 1, ? FROM users WHERE true \
         ON CONFLICT(user_id) DO UPDATE SET kill_switch = 1, updated_at = excluded.updated_at",
    )
    .bind(now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM unlock_tokens")
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    crate::scripts::disarm_all(&state)
        .await
        .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "trading.kill_all",
        json!({ "allUsers": true }),
        "ok",
    )
    .await;
    Ok((
        [(header::SET_COOKIE, pin_cookie("", 0))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

/// `GET /api/trading/state`: what the header badge and the unlock dialog show.
pub async fn state_of(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let user_id = crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info))
        .await
        .ok();
    let now = now_seconds();
    let unlocked = match trading_cookie(&headers) {
        Some(token) => token_seen(&state, user_id, &token)
            .await?
            .is_some_and(|seen| now - seen <= state.trading_idle()),
        None => false,
    };
    Ok(Json(json!({
        "pinSet": pin_hash(&state, user_id).await?.is_some(),
        "unlocked": unlocked,
        "killSwitch": kill_switch(&state, user_id).await?,
        "idleSecs": state.trading_idle(),
        "accounts": crate::accounts::state_accounts(&state, user_id).await?,
    })))
}

/// The guard for every trading route. The routes come later; this is the
/// contract they layer with.
pub async fn require_trading(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let Some(auth) = request.extensions().get::<AuthInfo>().cloned() else {
        return ApiError::unauthorized().into_response();
    };
    if !auth.is_session() {
        return forbidden("open_network", "open-network access never trades").into_response();
    }
    let Some(token) = trading_cookie(request.headers()) else {
        return forbidden("locked", "trading is locked").into_response();
    };
    let now = now_seconds();
    match token_seen(&state, auth.user_id(), &token).await {
        Ok(Some(seen)) if now - seen <= state.trading_idle() => {}
        Ok(_) => return forbidden("locked", "trading is locked").into_response(),
        Err(error) => return error.into_response(),
    }
    match kill_switch(&state, auth.user_id()).await {
        Ok(false) => {}
        Ok(true) => return forbidden("kill_switch", "the kill switch is on").into_response(),
        Err(error) => return error.into_response(),
    }
    let Some(account) = request
        .headers()
        .get("x-ocd-account")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
    else {
        return forbidden("account_required", "X-OCD-Account is required").into_response();
    };
    match account_enabled(&state, &account).await {
        Ok(true) => {}
        Ok(false) => {
            return forbidden("account_disabled", "trading is disabled for this account")
                .into_response()
        }
        Err(error) => return error.into_response(),
    }
    if let Err(error) =
        sqlx::query("UPDATE unlock_tokens SET seen_at = ? WHERE token = ? AND user_id = ?")
            .bind(now)
            .bind(&token)
            .bind(auth.user_id())
            .execute(&state.pool)
            .await
    {
        return ApiError::internal(error).into_response();
    }
    next.run(request).await
}

fn new_token() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

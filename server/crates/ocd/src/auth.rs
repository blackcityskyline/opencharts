//! Password login and the session cookie (docs/BACKEND.md → Auth).
//!
//! Name and password against the `users` table (69.2): the password is an
//! argon2id hash, the configured `OCD_PASSWORD` becomes the owner's hash at
//! the first start, and every session carries its `user_id`. Omitting the
//! name still logs the owner in, for a client written before 69.5. Sessions
//! live in SQLite so a restart does not log every device out; the cookie is
//! opaque and Secure, so the site must be used over HTTPS to stay logged in.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    net::{IpAddr, SocketAddr},
    sync::Mutex,
};

use std::fmt;

use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, MatchedPath, Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;

use crate::{now_seconds, AppState};

pub(crate) const COOKIE: &str = "ocd_session";
const SESSION_SECONDS: i64 = 30 * 24 * 60 * 60;
pub(crate) const MAX_FAILURES: u32 = 5;
const FAILURE_WINDOW_SECONDS: i64 = 60;

/// Loopback and the docker bridge/private ranges: a proxy on the same box.
pub(crate) const DEFAULT_TRUSTED_PROXIES: &str =
    "127.0.0.0/8,::1/128,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16";

#[derive(Debug, Clone, Copy)]
struct Net {
    base: IpAddr,
    prefix: u8,
}

impl Net {
    fn parse(entry: &str) -> Option<Self> {
        let (address, prefix) = match entry.trim().split_once('/') {
            Some((address, prefix)) => (address, Some(prefix.parse::<u8>().ok()?)),
            None => (entry.trim(), None),
        };
        let base: IpAddr = address.parse().ok()?;
        let width = if base.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(width);
        (prefix <= width).then_some(Self { base, prefix })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match (self.base, ip) {
            (IpAddr::V4(base), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(base) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(base), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(base) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// The client's address as the rate limiter should see it.
///
/// Behind nginx every connection comes from nginx, so `X-Real-IP` is honoured
/// only when the peer is one of `OCD_TRUSTED_PROXIES`; anything else is a
/// spoofable header and is ignored.
pub fn client_ip(peer: IpAddr, forwarded: Option<&str>, trusted: &str) -> IpAddr {
    if !nets_contain(trusted, peer) {
        return peer;
    }
    forwarded
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer)
}

/// True when `ip` falls inside one of the comma-separated CIDRs. An empty
/// spec matches nothing, which is the default: every request needs a session.
pub(crate) fn nets_contain(spec: &str, ip: IpAddr) -> bool {
    spec.split(',')
        .filter_map(Net::parse)
        .any(|net| net.contains(ip))
}

/// The client's address for this request, derived the same way the login
/// throttle derives it (23.3): `X-Real-IP` only from a trusted proxy.
pub(crate) fn request_ip(peer: IpAddr, headers: &HeaderMap, trusted: &str) -> IpAddr {
    let forwarded = headers
        .get("x-real-ip")
        .and_then(|value| value.to_str().ok());
    client_ip(peer, forwarded, trusted)
}

pub(crate) struct FailureWindow {
    pub(crate) started: i64,
    pub(crate) count: u32,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct LoginRequest {
    /// The account name; omitted means the owner (`OCD_OWNER`).
    #[serde(default)]
    pub name: Option<String>,
    pub password: String,
}

/// The token the middleware proved; handlers use it to end the session.
#[derive(Clone)]
pub struct SessionToken(pub String);

/// How a request authenticated, for `GET /api/me` and the trading guard.
#[derive(Clone)]
pub struct AuthInfo {
    kind: &'static str,
    ip: Option<IpAddr>,
    /// 51.5: the agent id of a bearer token, so its audit rows name it.
    id: Option<String>,
    /// 69.2: the user this request acts as. A session carries its login's
    /// user; an open-network client resolves to the owner (29.3).
    user_id: Option<i64>,
}

impl AuthInfo {
    /// A password/cookie session: the only kind that may unlock trading.
    pub fn session() -> Self {
        AuthInfo {
            kind: "session",
            ip: None,
            id: None,
            user_id: None,
        }
    }

    /// An open-network client: authenticated but never unlocked (39.3).
    pub fn network(ip: IpAddr) -> Self {
        AuthInfo {
            kind: "network",
            ip: Some(ip),
            id: None,
            user_id: None,
        }
    }

    /// A scoped API token (39.5); its scope is enforced by
    /// `api_tokens::require`, which runs after this middleware.
    pub fn api_token() -> Self {
        AuthInfo {
            kind: "token",
            ip: None,
            id: None,
            user_id: None,
        }
    }

    /// The same, once `require` has resolved the token row: the actor is the
    /// agent id (51.5).
    pub fn api_token_named(id: String) -> Self {
        AuthInfo {
            kind: "token",
            ip: None,
            id: Some(id),
            user_id: None,
        }
    }

    /// The user this request acts as (69.2), once admission has resolved it.
    pub fn user_id(&self) -> Option<i64> {
        self.user_id
    }

    /// Attach the resolved user (69.3, a bearer token's owner).
    pub fn with_user_id(mut self, user_id: Option<i64>) -> Self {
        self.user_id = user_id;
        self
    }

    /// 51.6: the row of a bearer token, so a trading route can load its mode.
    pub fn token_id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn is_session(&self) -> bool {
        self.kind == "session"
    }

    /// An open-network client: authenticated but never a trader (39.3).
    pub fn is_network(&self) -> bool {
        self.kind == "network"
    }

    /// The `actor` column of the audit log (39.4).
    pub fn actor(&self) -> String {
        if let Some(id) = &self.id {
            return crate::agents::actor(id);
        }
        match self.ip {
            Some(ip) => format!("{}:{ip}", self.kind),
            None => self.kind.to_owned(),
        }
    }
}

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// Extra top-level fields for a structured MCP tool error (e.g. a stale
    /// save's `currentVersion`). HTTP handlers usually return their own body.
    extra: Option<serde_json::Value>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            extra: None,
        }
    }

    pub(crate) fn with_extra(mut self, extra: serde_json::Value) -> Self {
        self.extra = Some(extra);
        self
    }

    pub(crate) fn extra(&self) -> Option<&serde_json::Value> {
        self.extra.as_ref()
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "login required")
    }

    /// Code, message and status, for the MCP dispatcher (48.3), which reports
    /// a handler failure inside a JSON-RPC result instead of as HTTP status.
    pub(crate) fn parts(&self) -> (&'static str, &str, StatusCode) {
        (self.code, &self.message, self.status)
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        tracing::error!("{error}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    }

    /// A heavy read hit its per-request budget (49.1). The read connection is
    /// freed when the query future is dropped, so the next request is served.
    pub fn too_slow(seconds: u64) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "query_too_slow",
            format!("the query took longer than {seconds} s; narrow the range"),
        )
    }
}

/// For a caller that cannot answer with the status itself (the startup import),
/// and never an API response: a message here may name a field but never a value.
impl fmt::Debug for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ApiError({}: {})", self.code, self.message)
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({
                "error": { "code": self.code, "message": self.message }
            })),
        )
            .into_response()
    }
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = payload.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            r#"expected {"name": "...", "password": "..."}"#,
        )
    })?;
    let ip = request_ip(addr.ip(), &headers, &state.trusted_proxies);
    let now = now_seconds();
    let failure_now = state.clock_now();
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(crate::sources::owner, str::to_owned);

    if is_locked(&state.failures, ip, failure_now, FAILURE_WINDOW_SECONDS) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many failed logins, retry in a minute",
        ));
    }

    let user_id = crate::users::authenticate(&state.pool, &name, &body.password, &state.password)
        .await
        .map_err(ApiError::internal)?;
    let Some(user_id) = user_id else {
        record_failure(&state.failures, ip, failure_now, FAILURE_WINDOW_SECONDS);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "wrong name or password",
        ));
    };

    state
        .failures
        .lock()
        .expect("login failure map")
        .remove(&ip);
    let token = new_token().map_err(ApiError::internal)?;
    let expires = now + SESSION_SECONDS;
    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query(
        "INSERT INTO sessions (token, created_at, expires_at, user_id) VALUES (?, ?, ?, ?)",
    )
    .bind(&token)
    .bind(now)
    .bind(expires)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let cookie = format!(
        "{COOKIE}={token}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={SESSION_SECONDS}"
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(json!({ "ok": true, "user_id": user_id })),
    )
        .into_response())
}

pub async fn logout(
    State(state): State<AppState>,
    session: Option<Extension<SessionToken>>,
) -> Result<Response, ApiError> {
    if let Some(Extension(SessionToken(token))) = session {
        sqlx::query("DELETE FROM sessions WHERE token = ?")
            .bind(token)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    let cookie = format!("{COOKIE}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

pub async fn me(Extension(auth): Extension<AuthInfo>) -> Json<serde_json::Value> {
    let mut body = json!({ "ok": true, "auth": auth.kind });
    if let Some(ip) = auth.ip {
        body["ip"] = json!(ip.to_string());
    }
    if let Some(user_id) = auth.user_id {
        body["user_id"] = json!(user_id);
    }
    Json(body)
}

/// 69.9: the account screen's data — who this session is, and every live
/// session of that user. The id is a hash of the token, so a listing never
/// hands out a working cookie.
fn session_id(token: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(token.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A route only a password session may use: a bearer token must not list,
/// revoke or rotate cookies. Returns the caller's user and its token.
fn session_of(
    auth: Option<&AuthInfo>,
    session: Option<&SessionToken>,
) -> Result<(i64, String), ApiError> {
    let session = session.ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "session_required",
            "only a password session may manage the account",
        )
    })?;
    let user_id = auth
        .and_then(|info| (info.is_session()).then(|| info.user_id()).flatten())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "session_required",
                "only a password session may manage the account",
            )
        })?;
    Ok((user_id, session.0.clone()))
}

pub async fn account(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    session: Option<Extension<SessionToken>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (user_id, token) = session_of(
        auth.as_ref().map(|Extension(info)| info),
        session.as_ref().map(|Extension(token)| token),
    )?;
    let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let now = now_seconds();
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT token, created_at, expires_at FROM sessions \
         WHERE user_id = ? AND expires_at > ? ORDER BY created_at DESC",
    )
    .bind(user_id)
    .bind(now)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let current = session_id(&token);
    let sessions: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(row, created, expires)| {
            let id = session_id(&row);
            json!({
                "id": id,
                "created": created,
                "expires": expires,
                "current": id == current,
            })
        })
        .collect();
    Ok(Json(
        json!({ "name": name, "user_id": user_id, "sessions": sessions }),
    ))
}

/// Ends one of this user's sessions at once; revoking the caller's own also
/// clears its cookie, so the browser does not keep a dead one.
pub async fn revoke_session(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    auth: Option<Extension<AuthInfo>>,
    session: Option<Extension<SessionToken>>,
) -> Result<Response, ApiError> {
    let (user_id, token) = session_of(
        auth.as_ref().map(|Extension(info)| info),
        session.as_ref().map(|Extension(token)| token),
    )?;
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT token FROM sessions WHERE user_id = ? AND expires_at > ?")
            .bind(user_id)
            .bind(now_seconds())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some(victim) = rows
        .into_iter()
        .find(|row| constant_time_eq(session_id(row).as_bytes(), id.as_bytes()))
    else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such session",
        ));
    };
    sqlx::query("DELETE FROM sessions WHERE token = ?")
        .bind(&victim)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if victim == token {
        let cookie = format!("{COOKIE}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0");
        return Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
pub struct PasswordBody {
    #[serde(rename = "currentPassword")]
    current_password: String,
    #[serde(rename = "newPassword")]
    new_password: String,
}

/// A password change proves the current password, takes a new one of at least
/// eight characters, and ends every other session of the user.
pub async fn change_password(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    session: Option<Extension<SessionToken>>,
    Json(body): Json<PasswordBody>,
) -> Result<Response, ApiError> {
    let (user_id, token) = session_of(
        auth.as_ref().map(|Extension(info)| info),
        session.as_ref().map(|Extension(token)| token),
    )?;
    if body.new_password.chars().count() < 8 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the password must be at least 8 characters",
        ));
    }
    let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    // The stored hash is checked, never the env fallback: a fallback that
    // still matched would otherwise let a wrong password through.
    let ok = crate::users::authenticate(&state.pool, &name, &body.current_password, "")
        .await
        .map_err(ApiError::internal)?
        .is_some();
    if !ok {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "wrong current password",
        ));
    }
    let hash = crate::users::hash_password(body.new_password)
        .await
        .map_err(ApiError::internal)?;
    // One transaction: a stored password with the other sessions still alive
    // would break the promise the screen makes.
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(hash)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token != ?")
        .bind(user_id)
        .bind(&token)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// State-changing requests must come from this site. An open network has no
/// SameSite cookie to lean on, so a page on any LAN device could otherwise
/// drive the API with the browser's ambient trust (29.2).
pub async fn require_same_origin(request: Request, next: Next) -> Response {
    let state_changing = matches!(
        *request.method(),
        Method::PUT | Method::POST | Method::PATCH | Method::DELETE
    );
    if state_changing && cross_origin(request.headers()) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "cross-origin request",
        )
        .into_response();
    }
    next.run(request).await
}

/// True when a browser says the request came from another site: `Origin` with
/// a foreign host, or `Sec-Fetch-Site: cross-site`. Requests with neither
/// header (curl, smoke, the notifier) pass.
pub(crate) fn cross_origin(headers: &HeaderMap) -> bool {
    if headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) == Some("cross-site") {
        return true;
    }
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    match (
        origin_host(origin),
        headers.get(header::HOST).and_then(|v| v.to_str().ok()),
    ) {
        (Some(origin), Some(host)) => !origin.eq_ignore_ascii_case(host),
        _ => true,
    }
}

/// `https://host:port/path` → `host:port`; `null` and garbage → `None`.
fn origin_host(origin: &str) -> Option<&str> {
    let (_, rest) = origin.split_once("://")?;
    let host = rest.split('/').next()?;
    (!host.is_empty()).then_some(host)
}

/// The owner's user id, creating his row if this state never went through
/// `db::open` (tests, embeddings). Production binds it at startup
/// (`with_owner`), so this is a lookup at most there.
pub(crate) async fn resolve_owner(state: &AppState) -> Result<Option<i64>, ApiError> {
    if let Some(id) = state.owner_id {
        return Ok(Some(id));
    }
    match crate::users::owner_id_by_name(&state.pool, &crate::sources::owner()).await {
        Ok(Some(id)) => Ok(Some(id)),
        Ok(None) => crate::users::ensure_owner(&state.pool, &crate::sources::owner())
            .await
            .map(Some)
            .map_err(ApiError::internal),
        Err(error) => Err(ApiError::internal(error)),
    }
}

/// The user a handler acts for (69.3): admission resolved one — the session's,
/// the open network's owner, or the token's owner.
///
/// A bearer token whose row carries no `user_id` gets no fallback: minting
/// stamps one and startup backfills the rest, so a NULL here is a row nobody
/// stamped — guessing the owner would silently act for him. Sessions and
/// open-network clients keep the owner fallback (legacy sessions predate the
/// binding, 69.2; the network rule is 29.3 by design).
pub(crate) async fn acting_user(
    state: &AppState,
    auth: Option<&AuthInfo>,
) -> Result<i64, ApiError> {
    if let Some(id) = auth.and_then(AuthInfo::user_id) {
        return Ok(id);
    }
    match auth.map(|info| info.kind) {
        Some("token") => Err(ApiError::unauthorized()),
        _ => resolve_owner(state)
            .await?
            .ok_or_else(ApiError::unauthorized),
    }
}

/// 70.18: the one parser for `Authorization`. `Ok(None)` only when the header
/// is absent; an empty, malformed or duplicated header is a 401, so it never
/// falls through to a cookie session or the open-network path.
pub(crate) fn authorization_bearer(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let malformed = || {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "malformed authorization header",
        )
    };
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(malformed());
    }
    let text = value.to_str().map_err(|_| malformed())?;
    let (scheme, token) = text.split_once(' ').ok_or_else(malformed)?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || token.is_empty()
        || token.contains(char::is_whitespace)
    {
        return Err(malformed());
    }
    Ok(Some(token.to_owned()))
}

/// Guards everything behind login: an open-network client, or a valid,
/// unexpired session. A network client carries no cookie and no token.
pub async fn require_session(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| request_ip(addr.ip(), request.headers(), &state.trusted_proxies));
    let bearer = match authorization_bearer(request.headers()) {
        Ok(value) => value.is_some(),
        Err(error) => return error.into_response(),
    };
    if bearer {
        // A bearer token bypasses the cookie; `api_tokens::require` decides
        // whether the token is real and whether its scope covers this route,
        // owner-only ones included (it answers `session_required` there).
        request.extensions_mut().insert(AuthInfo::api_token());
    } else {
        let open_ip = ip.filter(|ip| state.is_open(*ip));
        let cookie = cookie_token(request.headers());
        let session = match cookie {
            Some(token) => match session_valid(&state, &token).await {
                Ok(user_id) => Some((token, user_id)),
                Err(error) if open_ip.is_some() && error.parts().2 == StatusCode::UNAUTHORIZED => {
                    None
                }
                Err(error) => return error.into_response(),
            },
            None => None,
        };
        if let Some((token, user_id)) = session {
            // 73.17: a valid password session is the stronger credential and
            // wins even when the client also comes from an open network.
            let user_id = match user_id {
                Some(id) => Some(id),
                None => resolve_owner(&state).await.unwrap_or(None),
            };
            request.extensions_mut().insert(SessionToken(token));
            request.extensions_mut().insert(AuthInfo {
                kind: "session",
                ip: None,
                id: None,
                user_id,
            });
        } else {
            let Some(ip) = open_ip else {
                return ApiError::unauthorized().into_response();
            };
            // An open-network client acts as the owner (29.3): what is reachable
            // with no cookie was reachable before users existed, and he owns it.
            // No cookie, an expired one or an unknown one all land here.
            let owner_id = match resolve_owner(&state).await {
                Ok(id) => id,
                Err(error) => {
                    tracing::warn!("resolving the owner for an open-network client: {error}");
                    None
                }
            };
            request.extensions_mut().insert(AuthInfo {
                kind: "network",
                ip: Some(ip),
                id: None,
                user_id: owner_id,
            });
        }
    }
    // 69.11: an owner-only route is the whole box, not a user's rows. Refused
    // by name, after the actor resolved, so the answer says why. Every branch
    // reaches this check, open-network included; a token is left to
    // `api_tokens::require`, which owns its refusal code.
    if !bearer && is_owner_only(&request) {
        let owner = resolve_owner(&state).await.ok().flatten();
        let actor = request
            .extensions()
            .get::<AuthInfo>()
            .and_then(|info| info.user_id);
        if owner.is_none() || actor != owner {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "owner_only",
                "only the owner may use this route",
            )
            .into_response();
        }
    }
    next.run(request).await
}

/// The 51.12 table's class for the route this request matched.
fn is_owner_only(request: &Request) -> bool {
    request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .and_then(|path| crate::openapi::access_of(request.method(), path))
        == Some(crate::openapi::Access::OwnerOnly)
}

/// The same check the middleware makes, for upgrades that bypass it (`/ws`):
/// the session's user, if the row carries one yet.
pub(crate) async fn session_valid(state: &AppState, token: &str) -> Result<Option<i64>, ApiError> {
    let now = now_seconds();
    let row: Option<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT s.expires_at, s.user_id, u.disabled FROM sessions s \
         LEFT JOIN users u ON u.id = s.user_id WHERE s.token = ?",
    )
    .bind(token)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    match row {
        // A disabled user's standing session ends with the refusal; a legacy
        // session with no user row yet joins as enabled.
        Some((expires, user_id, disabled)) if expires > now && disabled != Some(1) => Ok(user_id),
        _ => Err(ApiError::unauthorized()),
    }
}

/// Shared by the login throttle and the trading PIN throttle (39.3): five
/// failures inside `window_seconds` lock that address.
pub(crate) fn is_locked(
    failures: &Mutex<HashMap<IpAddr, FailureWindow>>,
    ip: IpAddr,
    now: i64,
    window_seconds: i64,
) -> bool {
    failures
        .lock()
        .expect("failure map")
        .get(&ip)
        .is_some_and(|window| now - window.started < window_seconds && window.count >= MAX_FAILURES)
}

pub(crate) fn record_failure(
    failures: &Mutex<HashMap<IpAddr, FailureWindow>>,
    ip: IpAddr,
    now: i64,
    window_seconds: i64,
) {
    let mut failures = failures.lock().expect("failure map");
    let window = failures.entry(ip).or_insert(FailureWindow {
        started: now,
        count: 0,
    });
    if now - window.started >= window_seconds {
        window.started = now;
        window.count = 0;
    }
    window.count += 1;
}

/// Compare without an early exit, so response time does not reveal the prefix.
pub(crate) fn constant_time_eq(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = 0u8;
    for index in 0..given.len().max(expected.len()) {
        diff |= given.get(index).copied().unwrap_or(0) ^ expected.get(index).copied().unwrap_or(0);
    }
    diff == 0 && given.len() == expected.len()
}

pub(crate) fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == COOKIE).then(|| value.to_owned())
        })
}

/// 32 bytes of kernel randomness, hex encoded: enough to make guessing hopeless.
fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn constant_time_compare_matches_only_equal_secrets() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secre", b"secret"));
        assert!(!constant_time_eq(b"secreu", b"secret"));
        assert!(!constant_time_eq(b"", b"secret"));
    }

    #[test]
    fn forwarded_addresses_are_used_only_from_a_trusted_peer() {
        let loopback: IpAddr = "127.0.0.1".parse().expect("ip");
        let forwarded: IpAddr = "203.0.113.7".parse().expect("ip");

        assert_eq!(
            client_ip(loopback, Some("203.0.113.7"), "127.0.0.0/8"),
            forwarded
        );
        assert_eq!(
            client_ip(loopback, Some("203.0.113.7"), "10.0.0.0/8"),
            loopback
        );
        assert_eq!(
            client_ip(loopback, Some("not an ip"), "127.0.0.0/8"),
            loopback
        );
        assert_eq!(client_ip(loopback, None, "127.0.0.0/8"), loopback);

        let v6: IpAddr = "::1".parse().expect("ip");
        let v6_forwarded: IpAddr = "2001:db8::1".parse().expect("ip");
        assert_eq!(client_ip(v6, Some("2001:db8::1"), "::1/128"), v6_forwarded);
        assert_eq!(client_ip(v6, Some("2001:db8::1"), "127.0.0.0/8"), v6);
    }

    #[test]
    fn cookie_is_found_between_others() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=dark; ocd_session=abc123; other=1"),
        );
        assert_eq!(cookie_token(&headers).as_deref(), Some("abc123"));
        headers.insert(header::COOKIE, HeaderValue::from_static("theme=dark"));
        assert_eq!(cookie_token(&headers), None);
    }

    #[test]
    fn tokens_are_64_hex_characters() {
        let token = new_token().expect("urandom");
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }
}

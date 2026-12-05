//! Password login and the session cookie (docs/BACKEND.md → Auth).
//!
//! One user, one password from `OCD_PASSWORD`. Sessions live in SQLite so a
//! restart does not log every device out; the cookie is opaque and Secure, so
//! the site must be used over HTTPS to stay logged in.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    net::{IpAddr, SocketAddr},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;

pub(crate) const COOKIE: &str = "ocd_session";
const SESSION_SECONDS: i64 = 30 * 24 * 60 * 60;
const MAX_FAILURES: u32 = 5;
const FAILURE_WINDOW_SECONDS: i64 = 60;

pub(crate) struct FailureWindow {
    pub(crate) started: i64,
    pub(crate) count: u32,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub password: String,
}

/// The token the middleware proved; handlers use it to end the session.
#[derive(Clone)]
pub struct SessionToken(pub String);

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", "login required")
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
        tracing::error!("{error}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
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
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = payload.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            r#"expected {"password": "..."}"#,
        )
    })?;
    let ip = addr.ip();
    let now = now_seconds();

    if is_locked(&state.failures, ip, now) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many failed logins, retry in a minute",
        ));
    }

    if !constant_time_eq(body.password.as_bytes(), state.password.as_bytes()) {
        record_failure(&state.failures, ip, now);
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "wrong password",
        ));
    }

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
    sqlx::query("INSERT INTO sessions (token, created_at, expires_at) VALUES (?, ?, ?)")
        .bind(&token)
        .bind(now)
        .bind(expires)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let cookie = format!(
        "{COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={SESSION_SECONDS}"
    );
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response())
}

pub async fn logout(
    State(state): State<AppState>,
    Extension(SessionToken(token)): Extension<SessionToken>,
) -> Result<Response, ApiError> {
    sqlx::query("DELETE FROM sessions WHERE token = ?")
        .bind(token)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let cookie = format!("{COOKIE}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
}

pub async fn me() -> Json<serde_json::Value> {
    Json(json!({ "ok": true }))
}

/// Guards everything behind login: no valid, unexpired session → 401.
pub async fn require_session(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(token) = cookie_token(request.headers()) else {
        return ApiError::unauthorized().into_response();
    };
    let now = now_seconds();
    let expires =
        match sqlx::query_scalar::<_, i64>("SELECT expires_at FROM sessions WHERE token = ?")
            .bind(&token)
            .fetch_optional(&state.pool)
            .await
        {
            Ok(Some(expires)) => expires,
            Ok(None) => return ApiError::unauthorized().into_response(),
            Err(error) => return ApiError::internal(error).into_response(),
        };
    if expires <= now {
        return ApiError::unauthorized().into_response();
    }
    request.extensions_mut().insert(SessionToken(token));
    next.run(request).await
}

fn is_locked(failures: &Mutex<HashMap<IpAddr, FailureWindow>>, ip: IpAddr, now: i64) -> bool {
    failures
        .lock()
        .expect("login failure map")
        .get(&ip)
        .is_some_and(|window| {
            now - window.started < FAILURE_WINDOW_SECONDS && window.count >= MAX_FAILURES
        })
}

fn record_failure(failures: &Mutex<HashMap<IpAddr, FailureWindow>>, ip: IpAddr, now: i64) {
    let mut failures = failures.lock().expect("login failure map");
    let window = failures.entry(ip).or_insert(FailureWindow {
        started: now,
        count: 0,
    });
    if now - window.started >= FAILURE_WINDOW_SECONDS {
        window.started = now;
        window.count = 0;
    }
    window.count += 1;
}

/// Compare without an early exit, so response time does not reveal the prefix.
fn constant_time_eq(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = 0u8;
    for index in 0..given.len().max(expected.len()) {
        diff |= given.get(index).copied().unwrap_or(0) ^ expected.get(index).copied().unwrap_or(0);
    }
    diff == 0 && given.len() == expected.len()
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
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

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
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

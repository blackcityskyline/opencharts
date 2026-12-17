//! cTrader OAuth: connect instead of pasting tokens (docs/ROADMAP.md → 50.3).
//!
//! The URLs, scope and exchange come from the owner's working client
//! (`vicinae-extensions/ctrader-pl/src/api/oauth.ts`): plain HTTPS, not the
//! 5036 socket, and the token endpoint takes a **GET** with the parameters in
//! the query string. It answers `200` with `{"errorCode": …}` for a bad
//! request, so a 200 is not success.
//!
//! The `state` is random per authorisation, kept server-side for ten minutes
//! and bound to one account. A code delivered with any other state is refused
//! before it is exchanged, and a used state is gone.

use std::{collections::HashMap, sync::Mutex};

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{accounts, auth::ApiError, now_seconds, AppState};

pub const AUTHORIZE_URL: &str = "https://id.ctrader.com/my/settings/openapi/grantingaccess/";
pub const TOKEN_URL: &str = "https://openapi.ctrader.com/apps/token";
/// Read-only: the token this earns cannot place, amend or close an order.
pub const SCOPE: &str = "accounts";
/// Ten minutes to come back from cTrader.
pub const STATE_TTL: i64 = 600;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// `client_id`, `redirect_uri`, `scope`, `product` and `state`, in the order a
/// URLSearchParams writes them.
pub fn authorization_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
    let params = [
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("scope", SCOPE),
        ("product", "web"),
        ("state", state),
    ];
    let query = params
        .iter()
        .map(|(key, value)| format!("{}={}", key, encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{AUTHORIZE_URL}?{query}")
}

/// `encodeURIComponent`, close enough: the values here are a client id, an
/// https URL and hex, so unreserved characters plus `:` `/` are all that occur.
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A state token → the account it belongs to, until it expires.
#[derive(Default)]
pub struct States(Mutex<HashMap<String, Pending>>);

struct Pending {
    account: String,
    expires_at: i64,
}

impl States {
    /// A fresh random state, valid until `expires_at`. A state that cannot be
    /// drawn from the system entropy pool is an error, never a timestamp a
    /// stranger could guess (70.3).
    pub fn insert(&self, account: &str, expires_at: i64) -> Result<String, ApiError> {
        let state = crate::api_tokens::random_hex::<16>().map_err(ApiError::internal)?;
        let mut map = self.0.lock().expect("oauth states");
        // A map that only grows is a leak; a handshake a minute is not a
        // workload worth a sweeper.
        let now = now_seconds();
        map.retain(|_, pending| pending.expires_at > now);
        map.insert(
            state.clone(),
            Pending {
                account: account.to_owned(),
                expires_at,
            },
        );
        Ok(state)
    }

    /// Consume a state: the right one once, never twice and never past its
    /// deadline.
    pub fn take(&self, state: &str, now: i64) -> Option<String> {
        let pending = self.0.lock().expect("oauth states").remove(state)?;
        (pending.expires_at > now).then_some(pending.account)
    }
}

/// The message of a failed token request, with the URL stripped: its query
/// holds the client secret and the code.
fn token_error(error: reqwest::Error) -> String {
    error.without_url().to_string()
}

/// `OCD_PUBLIC_URL` when set; otherwise the request's own origin. nginx sends
/// `Host` and `X-Forwarded-Proto`, so the value the owner registers is the one
/// the browser used.
fn base_url(headers: &HeaderMap) -> String {
    if let Some(configured) = std::env::var("OCD_PUBLIC_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
    {
        return configured;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("localhost");
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("http");
    format!("{proto}://{host}")
}

fn redirect_uri(headers: &HeaderMap) -> String {
    format!("{}/api/oauth/ctrader/callback", base_url(headers))
}

#[derive(Deserialize)]
pub struct StartQuery {
    /// The account whose stored `client_id`/`client_secret` drive the flow.
    pub account: String,
}

/// `GET /api/oauth/ctrader/start`: the URL to send the browser to, plus the
/// exact redirect URI the owner must register.
pub async fn start(
    State(state): State<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    headers: HeaderMap,
    Query(query): Query<StartQuery>,
) -> Result<Json<Value>, ApiError> {
    // 69.3: another user's account never starts a flow here.
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let account = accounts::ctrader_account(&state.pool, Some(user_id), &query.account).await?;
    let fields = accounts::credential_fields(&state, &account)
        .await
        .ok_or_else(|| bad("this account has no stored cTrader client id"))?;
    let client_id = fields
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| bad("this account has no stored cTrader client id"))?;

    let redirect_uri = redirect_uri(&headers);
    let state_token = state
        .oauth_states()
        .insert(&account.id, now_seconds() + STATE_TTL)?;
    Ok(Json(json!({
        "url": authorization_url(client_id, &redirect_uri, &state_token),
        "redirectUri": redirect_uri,
        "scope": SCOPE,
    })))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub state: String,
    /// cTrader answers `?error=…` when the owner refuses the grant.
    #[serde(default)]
    pub error: String,
}

/// `GET /api/oauth/ctrader/callback`: check the state, exchange the code, store
/// the pair. A browser lands here, so the answer is a page, not JSON.
pub async fn callback(
    State(state): State<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Result<Response, ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    if !query.error.trim().is_empty() {
        return Err(bad(format!(
            "cTrader refused the authorisation: {}",
            query.error.trim()
        )));
    }
    let account_id = state
        .oauth_states()
        .take(query.state.trim(), now_seconds())
        .ok_or_else(|| bad("this authorisation expired or was already used; start it again"))?;
    if query.code.trim().is_empty() {
        return Err(bad("cTrader answered no code"));
    }
    let account = accounts::ctrader_account(&state.pool, Some(user_id), &account_id).await?;
    let fields = accounts::credential_fields(&state, &account)
        .await
        .ok_or_else(|| bad("the account has no stored cTrader client id"))?;
    let client_id = field(&fields, "client_id")
        .ok_or_else(|| bad("the account has no stored cTrader client id"))?;
    let client_secret = field(&fields, "client_secret")
        .or_else(|| field(&fields, "secret"))
        .ok_or_else(|| bad("the account has no stored cTrader secret"))?;

    let redirect_uri = redirect_uri(&headers);
    let token_url = state.ctrader_token_url();
    let route = crate::net::route(&state, None).await;
    let exchanged = exchange(
        &token_url,
        &client_id,
        &client_secret,
        query.code.trim(),
        &redirect_uri,
        &route,
    )
    .await?;

    let mut fields = fields;
    fields.insert("access_token".to_owned(), json!(exchanged.access_token));
    fields.insert("refresh_token".to_owned(), json!(exchanged.refresh_token));
    if let Some(expires_at) = exchanged.expires_at {
        fields.insert("expires_at".to_owned(), json!(expires_at));
    }
    accounts::store_fields(&state, account.user_id, &account_id, fields).await?;

    Ok(Html(
        "<!doctype html><meta charset=\"utf-8\"><title>cTrader authorised</title>\
         <body style=\"font:16px system-ui;padding:3rem\">\
         cTrader is connected. You can close this tab and return to the terminal.\
         </body>",
    )
    .into_response())
}

fn field(fields: &Map<String, Value>, key: &str) -> Option<String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

struct Exchanged {
    access_token: String,
    refresh_token: String,
    expires_at: Option<i64>,
}

/// The token endpoint: a GET with the parameters in the query string, and
/// `200` even for an error. The URL carries the client secret, so it is never
/// logged — only the error code is.
async fn exchange(
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
    route: &crate::net::Route,
) -> Result<Exchanged, ApiError> {
    let query = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("client_secret", client_secret),
    ]
    .iter()
    .map(|(key, value)| format!("{}={}", key, encode(value)))
    .collect::<Vec<_>>()
    .join("&");
    let response = route
        .http(crate::net::ClientKind::Rest)
        .get(format!("{token_url}?{query}"))
        .send()
        .await
        .map_err(|error| {
            // `reqwest::Error`'s `Display` embeds the request URL, and this
            // URL's query carries `client_secret` and the authorisation code;
            // log the failure without it (70.3).
            tracing::warn!(
                error = %token_error(error),
                "the cTrader token endpoint is unreachable"
            );
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "token_endpoint_unreachable",
                "the cTrader token endpoint is unreachable",
            )
        })?;
    let body: Value = response.json().await.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "token_endpoint_answer",
            "the cTrader token endpoint answered no JSON",
        )
    })?;
    // The pair sits at the top level or under `payload`, depending on the
    // endpoint version; the error code does the same.
    let payload = body.get("payload").filter(|value| value.is_object());
    let error = body
        .get("errorCode")
        .or_else(|| payload.and_then(|value| value.get("errorCode")));
    if let Some(error) = error {
        let description = body
            .get("description")
            .or_else(|| payload.and_then(|value| value.get("description")))
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(bad(format!(
            "cTrader refused the code exchange: {}{}",
            error.as_str().unwrap_or("UNKNOWN_ERROR"),
            if description.is_empty() {
                String::new()
            } else {
                format!(": {description}")
            }
        )));
    }
    let source = payload.unwrap_or(&body);
    let access_token = source
        .get("accessToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if access_token.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "token_endpoint_answer",
            "the cTrader token endpoint answered no access token",
        ));
    }
    let refresh_token = source
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let expires_at = source
        .get("expiresIn")
        .and_then(Value::as_i64)
        .map(|seconds| now_seconds() + seconds);
    Ok(Exchanged {
        access_token,
        refresh_token,
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 70.3: a state is 128 random bits as hex; the old fallback was
    /// `state-{nanos}-{pid}`, guessable from the clock.
    #[test]
    fn a_state_is_random_hex_and_never_a_timestamp() {
        let states = States::default();
        let first = states.insert("acct", now_seconds() + 60).expect("state");
        let second = states.insert("acct", now_seconds() + 60).expect("state");
        assert_ne!(first, second);
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()), "{first}");
        assert_eq!(states.take(&first, now_seconds()), Some("acct".to_owned()));
        assert_eq!(states.take(&first, now_seconds()), None);
    }

    /// 70.3: reqwest's own `Display` prints the URL, query included, and the
    /// token exchange puts `client_secret` and the code in that query. The
    /// logged message must be the URL-less one.
    #[tokio::test]
    async fn a_failed_token_request_logs_no_secret() {
        let url = "http://127.0.0.1:1/token?client_secret=super-secret-value&code=abc";
        let error = reqwest::Client::new()
            .get(url)
            .send()
            .await
            .expect_err("nothing listens on port 1");
        assert!(
            error.to_string().contains("super-secret-value"),
            "the raw error embeds the URL: {error}"
        );
        let logged = token_error(error);
        assert!(!logged.contains("super-secret-value"), "{logged}");
        assert!(!logged.contains("client_secret"), "{logged}");
    }
}

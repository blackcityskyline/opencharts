//! Outbound proxy profiles (docs/ROADMAP.md → 66.1).
//!
//! A profile is a name, a kind (`http`, `socks5`, `socks5h`), an address and
//! an optional login. The password goes into the secret store (39.1) and no
//! response, log line or audit row ever carries it: the wire shape says only
//! whether one exists, like a source's credential.
//!
//! The test connects the terminal's own handshake — HTTP CONNECT or SOCKS5 —
//! to a host the owner names, because that is the part a wrong password breaks.
//! It never asks a third-party "what is my address" service.
//!
//! The helpers here take a `TcpStream`; 66.3 generalizes them to
//! `AsyncRead + AsyncWrite` when TLS has to start after the tunnel is up.

use std::time::Duration;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    now_seconds, AppState,
};

/// The whole test, handshake included: longer only makes a broken proxy slow
/// and a mistyped address look like a timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The header cap of an HTTP CONNECT answer. A proxy that streams megabytes is
/// broken; the page must not wait for it.
const MAX_HEADER: usize = 8 * 1024;

const KINDS: [&str; 3] = ["http", "socks5", "socks5h"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `CONNECT host:port` on a request line.
    Http,
    /// SOCKS5 with the name resolved locally.
    Socks5,
    /// SOCKS5 with the name handed to the proxy.
    Socks5h,
}

impl Kind {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "http" => Some(Self::Http),
            "socks5" => Some(Self::Socks5),
            "socks5h" => Some(Self::Socks5h),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Socks5 => "socks5",
            Self::Socks5h => "socks5h",
        }
    }
}

/// The row as the server reads it. `password_ref` is the secret id, never the
/// value.
#[derive(Clone)]
pub struct ProxyRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password_ref: Option<String>,
    pub created_at: i64,
    /// When the owner last ran `/test`, `0` if never (66.4).
    pub last_test_at: i64,
    /// The class of that test's failure; empty means it passed.
    pub last_test_error: String,
    /// 69.3: whose profile this is.
    pub user_id: Option<i64>,
}

type Row = (
    String,
    String,
    String,
    String,
    i64,
    String,
    Option<String>,
    i64,
    i64,
    String,
    Option<i64>,
);

impl From<Row> for ProxyRow {
    fn from(row: Row) -> Self {
        ProxyRow {
            id: row.0,
            name: row.1,
            kind: row.2,
            host: row.3,
            // Every writer validates the port; a hand-edited row reads as 0,
            // which `check_port` would refuse on the next write.
            port: u16::try_from(row.4).unwrap_or(0),
            username: row.5,
            password_ref: row.6,
            created_at: row.7,
            last_test_at: row.8,
            last_test_error: row.9,
            user_id: row.10,
        }
    }
}

const COLUMNS: &str = "id, name, kind, host, port, username, password_ref, created_at, \
     last_test_at, last_test_error, user_id";

pub(crate) async fn rows(pool: &SqlitePool, user_id: i64) -> Result<Vec<ProxyRow>, sqlx::Error> {
    sqlx::query_as::<_, Row>(&format!(
        "SELECT {COLUMNS} FROM proxies WHERE user_id = ? ORDER BY created_at, name"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map(|list| list.into_iter().map(ProxyRow::from).collect())
}

pub(crate) async fn one(
    pool: &SqlitePool,
    user_id: i64,
    id: &str,
) -> Result<Option<ProxyRow>, sqlx::Error> {
    sqlx::query_as::<_, Row>(&format!(
        "SELECT {COLUMNS} FROM proxies WHERE user_id = ? AND id = ?"
    ))
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await
    .map(|row| row.map(ProxyRow::from))
}

/// The wire shape: no secret id, only whether one exists.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyView {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub created_at: i64,
    /// `0` until the owner tests this profile (66.4).
    pub last_test_at: i64,
    /// Empty when that test passed; otherwise the class it failed with.
    pub last_test_error: String,
}

impl From<ProxyRow> for ProxyView {
    fn from(row: ProxyRow) -> Self {
        ProxyView {
            id: row.id,
            name: row.name,
            kind: row.kind,
            host: row.host,
            port: row.port,
            username: row.username,
            has_password: row.password_ref.is_some(),
            created_at: row.created_at,
            last_test_at: row.last_test_at,
            last_test_error: row.last_test_error,
        }
    }
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// `pub` for the integration tests: the fake proxies in `tests/proxies.rs`
/// check the header the handshake writes.
pub fn basic_credentials(username: &str, password: &str) -> String {
    crate::mcp::base64(format!("{username}:{password}").as_bytes())
}

/// A host the profile may point at. A scheme, a path or whitespace in the
/// field is a typo, not a name; IPv6 literals are out of scope for now and say
/// so instead of being silently mis-parsed.
fn check_host(value: &str) -> Result<String, ApiError> {
    let text = value.trim();
    if text.is_empty() {
        return Err(bad("`host` is required"));
    }
    // ponytail: no `[::1]` proxy hosts yet; add bracketed parsing when a real
    // profile needs it.
    if text.len() > 255
        || text.contains(char::is_whitespace)
        || text.contains('/')
        || text.contains(':')
        || text.contains("://")
    {
        return Err(bad(format!(
            "{text:?} is not a host: give the name only, without a scheme, a path or a port"
        )));
    }
    Ok(text.to_owned())
}

fn check_port(value: i64) -> Result<u16, ApiError> {
    u16::try_from(value)
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| bad(format!("`port` must be 1..65535, not {value}")))
}

fn check_kind(value: &str) -> Result<Kind, ApiError> {
    Kind::parse(value.trim()).ok_or_else(|| {
        bad(format!(
            "`kind` must be one of {}, not {:?}",
            KINDS.join(", "),
            value
        ))
    })
}

fn check_name(value: &str) -> Result<String, ApiError> {
    let text = value.trim();
    if text.is_empty() {
        return Err(bad("`name` is required"));
    }
    if text.len() > 80 {
        return Err(bad("`name` holds at most 80 characters"));
    }
    Ok(text.to_owned())
}

fn check_username(value: &str) -> Result<String, ApiError> {
    let text = value.trim();
    if text.len() > 255 {
        return Err(bad("`username` holds at most 255 characters"));
    }
    Ok(text.to_owned())
}

/// A proxy row is the owner's surface: a bearer token may trade (51.6) but it
/// may not point the box at a proxy and probe ports through it.
pub(crate) fn session_only(auth: Option<&AuthInfo>) -> Result<(), ApiError> {
    if auth.is_some_and(AuthInfo::is_session) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "session_required",
        "only a password session may change a proxy",
    ))
}

/// Remove a secret a failed write no longer points at. Never fatal: the row
/// was not written, so at worst one ciphertext row stays unreachable.
async fn drop_secret(state: &AppState, user_id: Option<i64>, id: Option<&str>) {
    if let (Some(store), Some(id)) = (state.secrets(), id) {
        if let Err(error) = store.delete(user_id, id).await {
            tracing::warn!(%error, "an unused proxy secret could not be deleted");
        }
    }
}

fn new_id() -> String {
    crate::api_tokens::random_hex::<16>()
        .unwrap_or_else(|_| format!("pxy-{}-{}", now_seconds(), std::process::id()))
}

async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    id: &str,
    detail: serde_json::Value,
    result: &str,
) {
    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        action,
        Some(id),
        detail,
        result,
    )
    .await
    {
        tracing::warn!("audit write failed for {action}: {error}");
    }
}

async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// `GET /api/proxies`: the rows, never a password.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<ProxyView>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let list = rows(&state.pool, user_id)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(list.into_iter().map(ProxyView::from).collect()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub name: String,
    pub kind: String,
    pub host: String,
    pub port: i64,
    #[serde(default)]
    pub username: String,
    /// Written to the secret store, never to the row.
    #[serde(default)]
    pub password: Option<String>,
}

/// `POST /api/proxies`.
pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<ProxyView>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let name = check_name(&body.name)?;
    let kind = check_kind(&body.kind)?;
    let host = check_host(&body.host)?;
    let port = check_port(body.port)?;
    let username = check_username(&body.username)?;
    let password = body.password.unwrap_or_default();
    if !password.is_empty() && username.is_empty() {
        return Err(bad("`username` is required when a password is set"));
    }
    let password_ref = match password.is_empty() {
        true => None,
        false => Some(
            state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?
                .put(Some(user_id), &password)
                .await
                .map_err(ApiError::internal)?,
        ),
    };

    let id = new_id();
    // Both keys land together (69.3); the `owner` TEXT is a leftover that
    // nothing reads, kept because dropping it is a table rewrite.
    let owner_name = crate::users::name_of(&state.pool, user_id)
        .await
        .map_err(ApiError::internal)?
        .unwrap_or_else(crate::sources::owner);
    let inserted = sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, \
         created_at, user_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(owner_name)
    .bind(&name)
    .bind(kind.as_str())
    .bind(&host)
    .bind(i64::from(port))
    .bind(&username)
    .bind(&password_ref)
    .bind(now_seconds())
    .bind(user_id)
    .execute(&state.pool)
    .await;
    if let Err(error) = inserted {
        drop_secret(&state, Some(user_id), password_ref.as_deref()).await;
        return Err(match error {
            sqlx::Error::Database(ref failure) if failure.is_unique_violation() => {
                bad(format!("there is already a proxy named {name:?}"))
            }
            other => ApiError::internal(other),
        });
    }

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "proxy.create",
        &id,
        serde_json::json!({ "name": name, "kind": kind.as_str(), "host": host, "port": port }),
        "ok",
    )
    .await;

    let created = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the proxy row vanished"))?;
    Ok(Json(ProxyView::from(created)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<i64>,
    #[serde(default)]
    pub username: Option<String>,
    /// Omitted keeps the stored password, `""` deletes it, anything else
    /// replaces it. A form always sends the whole object, like a source's.
    #[serde(default)]
    pub password: Option<String>,
}

/// `PATCH /api/proxies/{id}`.
pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<ProxyView>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such proxy"))?;
    let name = match body.name {
        Some(value) => check_name(&value)?,
        None => current.name.clone(),
    };
    let kind = match body.kind {
        Some(value) => check_kind(&value)?,
        None => Kind::parse(&current.kind)
            .ok_or_else(|| ApiError::internal(format!("stored kind {:?} is gone", current.kind)))?,
    };
    let host = match body.host {
        Some(value) => check_host(&value)?,
        None => current.host.clone(),
    };
    let port = match body.port {
        Some(value) => check_port(value)?,
        None => current.port,
    };
    let username = match body.username {
        Some(value) => check_username(&value)?,
        None => current.username.clone(),
    };

    let mut password_ref = current.password_ref.clone();
    let mut replaced = None;
    if let Some(password) = body.password.as_deref() {
        if !password.is_empty() && username.is_empty() {
            return Err(bad("`username` is required when a password is set"));
        }
        if password.is_empty() {
            replaced = password_ref.take();
        } else {
            let store = state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
            let fresh = store
                .put(Some(user_id), password)
                .await
                .map_err(ApiError::internal)?;
            replaced = password_ref.replace(fresh);
        }
    }

    // A changed address has never been tested: the Sources page must not
    // claim the old test covered this configuration (66.4).
    let updated = sqlx::query(
        "UPDATE proxies SET name = ?, kind = ?, host = ?, port = ?, username = ?, \
         password_ref = ?, last_test_at = 0, last_test_error = '' WHERE user_id = ? AND id = ?",
    )
    .bind(&name)
    .bind(kind.as_str())
    .bind(&host)
    .bind(i64::from(port))
    .bind(&username)
    .bind(&password_ref)
    .bind(user_id)
    .bind(&id)
    .execute(&state.pool)
    .await;
    if let Err(error) = updated {
        // Only a fresh secret is ours to drop: an untouched one lives on the
        // row and must stay.
        if body
            .password
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        {
            drop_secret(&state, Some(user_id), password_ref.as_deref()).await;
        }
        return Err(match error {
            sqlx::Error::Database(ref failure) if failure.is_unique_violation() => {
                bad(format!("there is already a proxy named {name:?}"))
            }
            other => ApiError::internal(other),
        });
    }

    // After the row points at the fresh secret: a crash leaves an orphan, never
    // a dangling pointer.
    if let (Some(old), Some(store)) = (replaced, state.secrets()) {
        store
            .delete(Some(user_id), &old)
            .await
            .map_err(ApiError::internal)?;
    }

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "proxy.update",
        &id,
        serde_json::json!({
            "name": name,
            "kind": kind.as_str(),
            "host": host,
            "port": port,
            "replaced": body.password.is_some(),
        }),
        "ok",
    )
    .await;

    let updated = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the proxy row vanished"))?;
    Ok(Json(ProxyView::from(updated)))
}

/// `DELETE /api/proxies/{id}`.
pub async fn remove(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such proxy"))?;
    sqlx::query("DELETE FROM proxies WHERE user_id = ? AND id = ?")
        .bind(user_id)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    // The row is gone, so a store failure must not turn a delete into a 500:
    // the ciphertext left behind is unreachable.
    if let (Some(secret_id), Some(store)) = (current.password_ref.clone(), state.secrets()) {
        if let Err(error) = store.delete(Some(user_id), &secret_id).await {
            tracing::warn!(%error, "a deleted proxy's secret could not be removed");
        }
    }
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "proxy.delete",
        &id,
        serde_json::json!({ "name": current.name, "kind": current.kind }),
        "ok",
    )
    .await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// A proxy failure, classified: the class is what the UI shows and what 66.4
/// turns into the row's `proxy_error` state.
pub struct Failure {
    pub class: &'static str,
    pub message: String,
}

impl Failure {
    fn new(class: &'static str, message: String) -> Self {
        Failure { class, message }
    }
}

/// One profile, with the password already read from the store.
#[derive(Clone)]
pub struct Profile {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profile")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl Profile {
    /// The URL a client is configured with. A SOCKS5 login rides in the
    /// userinfo because that is the only place reqwest reads it from.
    pub(crate) fn url(&self) -> String {
        let scheme = match self.kind {
            Kind::Http => "http",
            Kind::Socks5 => "socks5",
            Kind::Socks5h => "socks5h",
        };
        let mut url = format!("{scheme}://{}:{}", self.host, self.port);
        // Every kind carries the login: reqwest reads it from the URL for an
        // HTTP forward proxy too, and a 407 is a silence the owner would blame
        // on the profile.
        if !self.username.is_empty() {
            url = format!(
                "{scheme}://{}:{}@{}:{}",
                encode(&self.username),
                encode(&self.password),
                self.host,
                self.port
            );
        }
        url
    }
}

/// Percent-encode userinfo, so a password with `@` or `/` still parses.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The test's answer: success, milliseconds, and the error class when it
/// failed. Never a credential.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub ok: bool,
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_class: Option<&'static str>,
}

/// 66.2: the first run reads `ALL_PROXY`/`NO_PROXY` into the global default,
/// once, the way every other environment seed becomes a row.
pub async fn seed_from_env(state: &AppState) {
    let env = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let all_proxy = env("ALL_PROXY").or_else(|| env("all_proxy"));
    let no_proxy = env("NO_PROXY").or_else(|| env("no_proxy"));
    seed_from_values(state, all_proxy.as_deref(), no_proxy.as_deref()).await;
}

/// The seed with explicit values, so tests do not mutate the process
/// environment.
pub async fn seed_from_values(state: &AppState, all_proxy: Option<&str>, no_proxy: Option<&str>) {
    if crate::kv::get_value(&state.pool, None, crate::net::SETTINGS_KEY)
        .await
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    let no_proxy = no_proxy.unwrap_or_default();
    let mut default = crate::net::DIRECT.to_owned();
    if let Some(url) = all_proxy {
        match seed_profile(state, url).await {
            Some(id) => default = id,
            None => tracing::warn!("ALL_PROXY is not a proxy URL; the default stays direct"),
        }
    }
    let value = serde_json::json!({ "default": default, "noProxy": no_proxy }).to_string();
    if let Err(error) = sqlx::query(
        "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted) VALUES (?, ?, ?, 1, ?, 0)",
    )
    .bind(crate::users::resolve_owner_id(&state.pool).await)
    .bind(crate::net::SETTINGS_KEY)
    .bind(&value)
    .bind(now_seconds())
    .execute(&state.pool)
    .await
    {
        tracing::warn!(%error, "the proxy default could not be written");
    }
}

/// The `ALL_PROXY` seed as a visible profile, so the owner can edit or delete
/// it like any other. A name already present is reused, never duplicated.
async fn seed_profile(state: &AppState, url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let kind = Kind::parse(parsed.scheme())?;
    let host = parsed.host_str()?.to_owned();
    let port = parsed.port().unwrap_or(match kind {
        Kind::Http => 8080,
        Kind::Socks5 | Kind::Socks5h => 1080,
    });
    let username = parsed.username().to_owned();
    // A password with no username is never sent, and 66.1 refuses one at the
    // API; the seed must not create what the API would reject.
    let password = match username.is_empty() {
        true => String::new(),
        false => parsed.password().unwrap_or_default().to_owned(),
    };
    let name = "ALL_PROXY".to_owned();
    let owner = crate::sources::owner();
    let owner_id = crate::users::resolve_owner_id(&state.pool).await;
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM proxies WHERE owner = ? AND name = ?")
            .bind(&owner)
            .bind(&name)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten();
    if let Some(id) = existing {
        return Some(id);
    }
    let password_ref = match password.is_empty() {
        true => None,
        false => Some(state.secrets()?.put(owner_id, &password).await.ok()?),
    };
    let id = new_id();
    sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, \
         created_at, user_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&owner)
    .bind(&name)
    .bind(kind.as_str())
    .bind(&host)
    .bind(i64::from(port))
    .bind(&username)
    .bind(&password_ref)
    .bind(now_seconds())
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .ok()?;
    Some(id)
}

/// Connect through the profile to `target:port` and report what happened. The
/// target is reached by the proxy; nothing is fetched from it, so a proxy with
/// a valid tunnel answers even when the host has no HTTP service.
pub async fn probe(profile: &Profile, target: &str, port: u16) -> Report {
    let started = std::time::Instant::now();
    let outcome = open(profile, target, port).await;
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match outcome {
        Ok(_) => Report {
            ok: true,
            ms,
            detail: Some(format!("tunnel to {target}:{port} is up")),
            error: None,
            error_class: None,
        },
        Err(failure) => Report {
            ok: false,
            ms,
            detail: None,
            error: Some(failure.message),
            error_class: Some(failure.class),
        },
    }
}

/// The open tunnel. The caller owns the socket from here: a test stops here,
/// a feed starts TLS on top of it (66.2, 66.3).
pub(crate) async fn open(profile: &Profile, target: &str, port: u16) -> Result<TcpStream, Failure> {
    let address = format!("{}:{}", profile.host, profile.port);
    let stream = match timeout(CONNECT_TIMEOUT, TcpStream::connect(&address)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            return Err(Failure::new(
                "connect",
                format!("cannot reach the proxy at {address}: {error}"),
            ))
        }
        Err(_) => {
            return Err(Failure::new(
                "timeout",
                format!(
                    "no answer from the proxy at {address} in {} s",
                    CONNECT_TIMEOUT.as_secs()
                ),
            ))
        }
    };
    // The handshake gets its own budget: a proxy that accepts and stalls must
    // not hold the settings page either.
    match timeout(
        CONNECT_TIMEOUT,
        handshake(stream, profile, target, port),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => Err(Failure::new(
            "timeout",
            format!(
                "the proxy at {address} accepted the connection but did not finish the handshake in {} s",
                CONNECT_TIMEOUT.as_secs()
            ),
        )),
    }
}

async fn handshake(
    mut stream: TcpStream,
    profile: &Profile,
    target: &str,
    port: u16,
) -> Result<TcpStream, Failure> {
    match profile.kind {
        Kind::Http => http_connect(&mut stream, profile, target, port).await?,
        Kind::Socks5 | Kind::Socks5h => socks_connect(&mut stream, profile, target, port).await?,
    }
    Ok(stream)
}

async fn http_connect(
    stream: &mut TcpStream,
    profile: &Profile,
    target: &str,
    port: u16,
) -> Result<(), Failure> {
    let mut request = format!("CONNECT {target}:{port} HTTP/1.1\r\nHost: {target}:{port}\r\n");
    if !profile.username.is_empty() {
        request.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            basic_credentials(&profile.username, &profile.password)
        ));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| {
            Failure::new("connect", format!("the proxy dropped the request: {error}"))
        })?;

    let mut answer = Vec::with_capacity(256);
    let mut chunk = [0_u8; 512];
    loop {
        let read = stream.read(&mut chunk).await.map_err(|error| {
            Failure::new(
                "connect",
                format!("the proxy dropped the connection during CONNECT: {error}"),
            )
        })?;
        if read == 0 {
            return Err(Failure::new(
                "proxy",
                "the proxy closed the connection without a CONNECT answer".to_owned(),
            ));
        }
        if answer.len() + read > MAX_HEADER {
            return Err(Failure::new(
                "proxy",
                "the proxy's CONNECT answer is not an HTTP header".to_owned(),
            ));
        }
        answer.extend_from_slice(&chunk[..read]);
        if answer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }

    let text = String::from_utf8_lossy(&answer);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| {
            Failure::new(
                "proxy",
                "the proxy's CONNECT answer has no status code".to_owned(),
            )
        })?;
    match status {
        200..=299 => Ok(()),
        407 => Err(Failure::new(
            "auth",
            "the proxy rejected the username or password (407)".to_owned(),
        )),
        other => Err(Failure::new(
            "http",
            format!("the proxy answered CONNECT with {other}"),
        )),
    }
}

async fn socks_connect(
    stream: &mut TcpStream,
    profile: &Profile,
    target: &str,
    port: u16,
) -> Result<(), Failure> {
    let offers_login = !profile.username.is_empty();
    let greeting: &[u8] = if offers_login {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    write(stream, greeting).await?;
    let [version, method] = read_array::<2>(stream).await?;
    if version != 0x05 {
        return Err(Failure::new(
            "proxy",
            format!("the proxy is not SOCKS5 (version {version})"),
        ));
    }
    match method {
        0x00 => {}
        0x02 if offers_login => {
            let username = profile.username.as_bytes();
            let password = profile.password.as_bytes();
            if username.len() > 255 || password.len() > 255 {
                return Err(Failure::new(
                    "auth",
                    "the username or password is too long for SOCKS5 (255 bytes)".to_owned(),
                ));
            }
            let mut login = Vec::with_capacity(3 + username.len() + password.len());
            login.push(0x01);
            login.push(username.len() as u8);
            login.extend_from_slice(username);
            login.push(password.len() as u8);
            login.extend_from_slice(password);
            write(stream, &login).await?;
            let [version, status] = read_array::<2>(stream).await?;
            if version != 0x01 {
                return Err(Failure::new(
                    "proxy",
                    format!("the proxy's login answer has version {version}"),
                ));
            }
            if status != 0x00 {
                return Err(Failure::new(
                    "auth",
                    "the proxy rejected the username or password".to_owned(),
                ));
            }
        }
        0x02 => {
            return Err(Failure::new(
                "auth",
                "the proxy asks for a login but the profile has no username".to_owned(),
            ))
        }
        0xff => {
            return Err(Failure::new(
                "auth",
                "the proxy accepted none of the offered login methods".to_owned(),
            ))
        }
        other => {
            return Err(Failure::new(
                "proxy",
                format!("the proxy chose an unsupported login method ({other})"),
            ))
        }
    }

    let mut request = vec![0x05, 0x01, 0x00];
    match profile.kind {
        Kind::Socks5h => {
            if target.len() > 255 {
                return Err(Failure::new(
                    "dns",
                    format!("{target:?} is too long for a SOCKS5 name"),
                ));
            }
            request.push(0x03);
            request.push(target.len() as u8);
            request.extend_from_slice(target.as_bytes());
        }
        Kind::Socks5 => {
            // Resolved here, so a name that cannot be looked up is a DNS
            // failure of this machine, not a proxy failure.
            let mut resolved = tokio::net::lookup_host((target, port))
                .await
                .map_err(|error| {
                    Failure::new("dns", format!("cannot resolve {target}: {error}"))
                })?;
            let address = resolved
                .next()
                .ok_or_else(|| Failure::new("dns", format!("{target} resolved to no address")))?;
            match address.ip() {
                std::net::IpAddr::V4(ip) => {
                    request.push(0x01);
                    request.extend_from_slice(&ip.octets());
                }
                std::net::IpAddr::V6(ip) => {
                    request.push(0x04);
                    request.extend_from_slice(&ip.octets());
                }
            }
        }
        Kind::Http => unreachable!("http takes the CONNECT path"),
    }
    request.extend_from_slice(&port.to_be_bytes());
    write(stream, &request).await?;

    let [version, reply, reserved, address_type] = read_array::<4>(stream).await?;
    if version != 0x05 || reserved != 0x00 {
        return Err(Failure::new(
            "proxy",
            format!("the proxy's CONNECT reply is malformed ({version}, {reply}, {reserved})"),
        ));
    }
    // A proxy that refuses usually closes right after these four bytes, so the
    // verdict comes before the bound address is read.
    match reply {
        0x00 => {}
        0x05 => {
            return Err(Failure::new(
                "connect",
                format!("the proxy could not reach {target}:{port} (connection refused)"),
            ))
        }
        other => {
            return Err(Failure::new(
                "proxy",
                format!("the proxy could not reach {target}:{port} (SOCKS5 reply {other})"),
            ))
        }
    }
    // Drain the bound address the reply carries, so the stream is left at a
    // message boundary for 66.3.
    match address_type {
        0x01 => {
            read_array::<4>(stream).await?;
        }
        0x04 => {
            read_array::<16>(stream).await?;
        }
        0x03 => {
            let [length] = read_array::<1>(stream).await?;
            let mut name = vec![0_u8; usize::from(length)];
            stream.read_exact(&mut name).await.map_err(|error| {
                Failure::new(
                    "proxy",
                    format!("the proxy's CONNECT reply is cut short: {error}"),
                )
            })?;
        }
        other => {
            return Err(Failure::new(
                "proxy",
                format!("the proxy's CONNECT reply names an address type {other}"),
            ))
        }
    }
    read_array::<2>(stream).await?;

    match reply {
        0x00 => Ok(()),
        0x05 => Err(Failure::new(
            "connect",
            format!("the proxy could not reach {target}:{port} (connection refused)"),
        )),
        other => Err(Failure::new(
            "proxy",
            format!("the proxy could not reach {target}:{port} (SOCKS5 reply {other})"),
        )),
    }
}

async fn write(stream: &mut TcpStream, bytes: &[u8]) -> Result<(), Failure> {
    stream.write_all(bytes).await.map_err(|error| {
        Failure::new(
            "connect",
            format!("the proxy dropped the handshake: {error}"),
        )
    })
}

async fn read_array<const N: usize>(stream: &mut TcpStream) -> Result<[u8; N], Failure> {
    let mut buffer = [0_u8; N];
    stream.read_exact(&mut buffer).await.map_err(|error| {
        Failure::new(
            "proxy",
            format!("the proxy's handshake is cut short: {error}"),
        )
    })?;
    Ok(buffer)
}

/// `POST /api/proxies/{id}/test`: `{host, port}` names what the proxy should
/// reach. The default port is 443, the common case for a source.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestBody {
    pub host: String,
    #[serde(default)]
    pub port: Option<i64>,
}

pub async fn test(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<TestBody>,
) -> Result<Json<Report>, ApiError> {
    session_only(auth.as_ref().map(|Extension(info)| info))?;
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such proxy"))?;
    let target = check_host(&body.host)?;
    let port = check_port(body.port.unwrap_or(443))?;
    let password = match &current.password_ref {
        Some(secret_id) => state
            .secrets()
            .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?
            .get(current.user_id, secret_id)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| bad("the stored password is gone"))?,
        None => String::new(),
    };
    let profile = Profile {
        kind: Kind::parse(&current.kind)
            .ok_or_else(|| ApiError::internal(format!("stored kind {:?} is gone", current.kind)))?,
        host: current.host.clone(),
        port: current.port,
        username: current.username.clone(),
        password,
    };
    let report = probe(&profile, &target, port).await;
    // The Sources page shows this against every source on the route (66.4).
    sqlx::query(
        "UPDATE proxies SET last_test_at = ?, last_test_error = ? WHERE user_id = ? AND id = ?",
    )
    .bind(crate::now_seconds())
    .bind(report.error_class.unwrap_or(""))
    .bind(user_id)
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "proxy.test",
        &id,
        serde_json::json!({
            "host": target,
            "port": port,
            "ok": report.ok,
            "ms": report.ms,
            "errorClass": report.error_class,
        }),
        if report.ok { "ok" } else { "failed" },
    )
    .await;
    Ok(Json(report))
}

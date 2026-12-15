//! 51.9 — the browser half of the MCP surface.
//!
//! Three tools (`ui_state`, `ui_command`, `ui_screenshot`) do nothing on the
//! server: they ask the most recently active tab over its `/ws` socket and
//! wait for that tab's answer. A request is one JSON frame with an id; the tab
//! answers `{"t":"ui_result","id":…,"ok":…}`, and the socket hands it back to
//! the waiting call. With no tab connected nothing is queued: the answer is
//! `no_ui_session`, because a command has no meaning without a view.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicI64, AtomicU64, Ordering},
        Arc, Mutex as StdMutex,
    },
    time::Duration,
};

use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    Extension,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::{
    agent_trade, api_tokens, api_tokens::TokenRow, audit, auth::ApiError, capabilities,
    now_seconds, AppState,
};

/// A tab answers in milliseconds; ten seconds is a hung tab, not a slow one.
const REQUEST_SECONDS: u64 = 10;

struct Client {
    id: u64,
    tx: mpsc::Sender<String>,
    last_active: Arc<AtomicI64>,
    /// 69.3: whose tab this is; UI requests go only to their owner's tabs.
    user_id: Option<i64>,
}

/// Connected tabs that can run UI commands. A request goes to the one that was
/// active most recently, mirroring 42.9's captures.
#[derive(Default)]
pub struct UiHub {
    clients: StdMutex<Vec<Client>>,
    next_id: AtomicU64,
    /// The request id, the tab it went to, and the waiting call. The tab id is
    /// part of the key so one tab cannot answer another tab's request.
    pending: Mutex<HashMap<u64, (u64, oneshot::Sender<Value>)>>,
}

impl UiHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// A slot for one socket. The returned reader feeds the socket; the clock
    /// is bumped by the socket on every incoming frame.
    pub fn register(&self, user_id: Option<i64>) -> (u64, mpsc::Receiver<String>, Arc<AtomicI64>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::channel(16);
        let last_active = Arc::new(AtomicI64::new(now_seconds()));
        self.clients.lock().expect("ui clients").push(Client {
            id,
            tx,
            last_active: last_active.clone(),
            user_id,
        });
        (id, rx, last_active)
    }

    pub fn unregister(&self, id: u64) {
        self.clients
            .lock()
            .expect("ui clients")
            .retain(|client| client.id != id);
    }

    pub fn connected(&self) -> usize {
        self.clients.lock().expect("ui clients").len()
    }

    /// Ask the newest tab to do one thing and wait for its reply.
    pub async fn request(
        &self,
        user_id: Option<i64>,
        op: &str,
        params: Value,
    ) -> Result<Value, ApiError> {
        self.request_frame(user_id, json!({ "op": op, "params": params }))
            .await
    }

    /// The same, for a command of the terminal's registry: the frame carries
    /// the id at the top level so a bridge never parses it out of `params`.
    pub(crate) async fn request_command(
        &self,
        user_id: Option<i64>,
        command: &str,
        params: Value,
    ) -> Result<Value, ApiError> {
        self.request_frame(
            user_id,
            json!({ "op": "command", "command": command, "params": params }),
        )
        .await
    }

    async fn request_frame(
        &self,
        user_id: Option<i64>,
        mut frame: Value,
    ) -> Result<Value, ApiError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        // Take the slot before sending, so a very fast answer finds a waiter.
        let Some(client) = self.pick(user_id) else {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "no_ui_session",
                "no terminal tab is connected",
            ));
        };
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, (client, tx));
        frame["t"] = json!("ui");
        frame["id"] = json!(id);
        if !self.send_to(client, &frame.to_string()) {
            self.pending.lock().await.remove(&id);
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "no_ui_session",
                "the terminal tab closed",
            ));
        }
        match tokio::time::timeout(Duration::from_secs(REQUEST_SECONDS), rx).await {
            Ok(Ok(reply)) => reply_value(reply),
            // The tab closed mid-request, or it took too long.
            Ok(Err(_)) | Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(ApiError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    "ui_timeout",
                    "the terminal tab did not answer",
                ))
            }
        }
    }

    /// The answer from tab `client` to request `id`; `false` when nobody waits
    /// any more, or when another tab tries to answer.
    pub async fn resolve(&self, client: u64, id: u64, reply: Value) -> bool {
        let mut pending = self.pending.lock().await;
        if pending.get(&id).is_none_or(|(owner, _)| *owner != client) {
            return false;
        }
        let Some((_, sender)) = pending.remove(&id) else {
            return false;
        };
        sender.send(reply).is_ok()
    }

    /// The most recently active tab of one user (69.3).
    fn pick(&self, user_id: Option<i64>) -> Option<u64> {
        let clients = self.clients.lock().expect("ui clients");
        clients
            .iter()
            .filter(|client| client.user_id == user_id)
            .max_by_key(|client| client.last_active.load(Ordering::Relaxed))
            .map(|client| client.id)
    }

    /// One frame to one tab; a full channel means the tab is gone.
    fn send_to(&self, client: u64, message: &str) -> bool {
        let mut clients = self.clients.lock().expect("ui clients");
        let Some(index) = clients.iter().position(|entry| entry.id == client) else {
            return false;
        };
        match clients[index].tx.try_send(message.to_owned()) {
            Ok(()) => true,
            Err(_) => {
                clients.remove(index);
                false
            }
        }
    }
}

/// `{"ok":true,"result":…}` or `{"ok":false,"error":{"code","message"}}`.
fn reply_value(reply: Value) -> Result<Value, ApiError> {
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
    }
    let code = reply["error"]["code"]
        .as_str()
        .unwrap_or("ui_failed")
        .to_owned();
    let message = reply["error"]["message"]
        .as_str()
        .unwrap_or("the tab refused the command")
        .to_owned();
    Err(ApiError::new(
        StatusCode::BAD_GATEWAY,
        "ui_failed",
        format!("{code}: {message}"),
    ))
}

/// `ui_state`: whatever the tab shows right now.
pub(crate) async fn state(state: &AppState, token: &TokenRow) -> Result<Value, ApiError> {
    state.ui().request(token.user_id, "state", json!({})).await
}

/// `ui_command`: run one browser command. A money command passes exactly the
/// 51.6 gate first, and needs the owner's per-account switch on.
pub(crate) async fn command(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Value, ApiError> {
    let name = args.get("command").and_then(Value::as_str).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`command` is required",
        )
    })?;
    let Some(row) = capabilities::browser(name) else {
        let known = capabilities::browser_all()
            .iter()
            .map(|row| row.name)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "unknown_command",
            format!("unknown command {name:?}; known: {known}"),
        ));
    };
    let mut params = args.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`params` must be an object",
        ));
    }
    if row.effect == capabilities::Effect::MovesMoney {
        if !token.scopes.iter().any(|scope| scope == "trade") {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "scope",
                "a money command needs the `trade` scope as well as `ui`",
            ));
        }
        let account = args
            .get("accountId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "a money command needs `accountId`",
                )
            })?;
        let symbol = params
            .get("symbol")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let lots = params
            .get("lots")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        agent_trade::guard_ui(state, token, account, symbol, lots).await?;
        params["accountId"] = json!(account);
    }
    // Drawings and alert lines made by an agent say so, so the owner can find,
    // recognize and delete them.
    if name.starts_with("chart.drawing.") || name == "chart.alert.create" {
        params["agent"] = json!(format!("agent:{}", token.label));
    }
    state
        .ui()
        .request_command(token.user_id, name, params)
        .await
}

/// `ui_screenshot`: the tab renders the chart and returns a PNG data URL.
pub(crate) async fn screenshot(
    state: &AppState,
    token: &TokenRow,
) -> Result<(String, String), ApiError> {
    let reply = state
        .ui()
        .request(token.user_id, "screenshot", json!({}))
        .await?;
    let png = reply.get("png").and_then(Value::as_str).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "ui_failed",
            "the tab sent no image",
        )
    })?;
    let mime = reply
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    Ok((png.to_owned(), mime.to_owned()))
}

/// `POST /api/trading/agents/{id}/ui-money`: the owner's switch for one agent
/// and account. A live account needs the typed account name and the PIN; MCP
/// has no path here.
pub async fn set_ui_money(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    axum::extract::Path(token_id): axum::extract::Path<String>,
    axum::Json(body): axum::Json<UiMoneyBody>,
) -> Result<axum::Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    api_tokens::session_only(auth).await?;
    if !crate::trading::is_unlocked(&state, auth.and_then(|info| info.user_id()), &headers).await? {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "locked",
            "unlock trading before changing an agent's permissions",
        ));
    }
    let known: Option<String> =
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE id = ? AND (? IS NULL OR user_id = ?)")
            .bind(&token_id)
            .bind(auth.and_then(|info| info.user_id()))
            .bind(auth.and_then(|info| info.user_id()))
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if known.is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("unknown agent {token_id:?}"),
        ));
    }
    let Some((label, platform, secret)) = sqlx::query_as::<_, (String, String, Option<String>)>(
        "SELECT label, platform, secret_id FROM accounts WHERE id = ?",
    )
    .bind(&body.account_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("unknown account {:?}", body.account_id),
        ));
    };
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM agent_modes WHERE token_id = ? AND account_id = ?")
            .bind(&token_id)
            .bind(&body.account_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if exists.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the agent has no mode on this account; give it one first",
        ));
    }
    // Turning it on for a live account is a human decision: type the account's
    // name and the PIN. A simulated account cannot lose money, so the unlocked
    // session is enough.
    if body.enabled
        && !crate::trading_api::simulated(&state, &platform, &body.account_id, secret.as_deref())
            .await?
    {
        let Some(pin) = body.pin.clone() else {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "pin_required",
                "a live account needs the PIN",
            ));
        };
        if body.account_name.as_deref().map(str::trim) != Some(label.as_str()) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "account_name",
                format!("type the account name ({label:?}) exactly to enable this"),
            ));
        };
        let ip = crate::auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
        let pin_owner = crate::auth::acting_user(&state, auth).await?;
        crate::trading::check_pin(&state, ip, pin_owner, pin).await?;
    }
    sqlx::query(
        "UPDATE agent_modes SET ui_money = ?, updated_at = ? WHERE token_id = ? AND account_id = ?",
    )
    .bind(i64::from(body.enabled))
    .bind(now_seconds())
    .bind(&token_id)
    .bind(&body.account_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if let Err(error) = audit::record_for(
        &state.pool,
        auth.and_then(|info| info.user_id()),
        &audit::actor(auth),
        "agent.ui_money",
        Some(&body.account_id),
        json!({ "tokenId": token_id, "enabled": body.enabled }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for agent.ui_money: {error}");
    }
    Ok(axum::Json(json!({
        "accountId": body.account_id,
        "uiMoney": body.enabled,
    })))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiMoneyBody {
    pub account_id: String,
    pub enabled: bool,
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub account_name: Option<String>,
}

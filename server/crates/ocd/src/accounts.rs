//! Trading accounts (docs/ROADMAP.md → 39.2).
//!
//! An account is metadata plus a pointer to an encrypted credential. The
//! credential never leaves the server: no response carries it, its row id, or
//! the `secret_id` column. `POST /api/accounts/:id/test` builds the platform
//! adapter with the decrypted credential and reports only success or the
//! adapter's own message.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::SqlitePool;

use oc_core::broker::{AccountingMode, BrokerAdapter, PaperBroker};

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    broker::BrokerStore,
    ctrader, AppState,
};

/// One audit row per change; a failed write must not undo the change the owner
/// asked for, so the error is logged and dropped.
pub(crate) async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    account: &str,
    detail: serde_json::Value,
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

/// `platform, credential` → a live adapter. There is no real adapter yet
/// (36.2–36.5 are blocked on platform keys), so `main` leaves this empty and
/// tests install a fake.
pub type AdapterFactory = Arc<
    dyn Fn(&str, &str) -> Result<Box<dyn oc_core::broker::BrokerAdapter>, String> + Send + Sync,
>;

const MODES: [&str; 3] = ["demo", "live", "prop"];

/// 73.20: the key of the legacy hidden label. Only the one-time migration reads
/// it; new writes use `accounts.login`.
const LOGIN_TAG_PREFIX: &str = "ocd-ctrader-login:";

fn visible_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter(|tag| !tag.starts_with(LOGIN_TAG_PREFIX))
        .cloned()
        .collect()
}

/// 73.20: move legacy `ocd-ctrader-login:<login>` tags into `accounts.login`.
/// Idempotent: only rows still carrying the hidden label are touched, and the
/// count is logged only when something changed.
pub async fn migrate_login_tags(pool: &SqlitePool) -> Result<usize, sqlx::Error> {
    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT id, tags, login FROM accounts WHERE tags LIKE ? ORDER BY id")
            .bind(format!("%{LOGIN_TAG_PREFIX}%"))
            .fetch_all(pool)
            .await?;
    let mut tx = pool.begin().await?;
    let mut changed = 0usize;
    for (id, raw_tags, existing_login) in rows {
        let existing_login = existing_login.filter(|value| !value.trim().is_empty());
        let tags: Vec<String> = serde_json::from_str(&raw_tags).unwrap_or_default();
        let hidden = tags.iter().find_map(|tag| {
            tag.strip_prefix(LOGIN_TAG_PREFIX)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        });
        if hidden.is_none() {
            continue;
        }
        let visible: Vec<String> = visible_tags(&tags);
        let next_tags = serde_json::to_string(&visible).unwrap_or_else(|_| "[]".to_owned());
        let result = sqlx::query("UPDATE accounts SET login = ?, tags = ? WHERE id = ?")
            .bind(existing_login.or(hidden))
            .bind(next_tags)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() > 0 {
            changed += 1;
        }
    }
    tx.commit().await?;
    if changed > 0 {
        tracing::info!(count = changed, "migrated legacy cTrader login tags");
    }
    Ok(changed)
}

async fn update_account_login(
    state: &AppState,
    user_id: Option<i64>,
    account_id: &str,
    login: Option<&str>,
) -> Result<(), ApiError> {
    let login = login.map(str::trim).filter(|value| !value.is_empty());
    match user_id {
        Some(user_id) => {
            sqlx::query("UPDATE accounts SET login = ? WHERE id = ? AND user_id = ?")
                .bind(login)
                .bind(account_id)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        }
        None => {
            sqlx::query("UPDATE accounts SET login = ? WHERE id = ?")
                .bind(login)
                .bind(account_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        }
    }
    Ok(())
}

/// One row from `accounts`, including the pointer that never leaves the server.
#[derive(Clone)]
pub struct StoredAccount {
    pub id: String,
    pub label: String,
    pub platform: String,
    pub mode: String,
    pub group_name: String,
    pub tags: Vec<String>,
    pub policy_note: String,
    pub secret_id: Option<String>,
    /// 73.18: nullable id of the same user's cTrader data source whose
    /// credential this account reuses; no secret copy lives on the account.
    pub credential_source: Option<String>,
    /// 73.20: the chosen cTrader trader login (own column, never a tag).
    pub login: Option<String>,
    pub trading_enabled: bool,
    pub created_at: i64,
    // The lab model (52.1); 44.2's balance, currency and accounting mode stay
    // in the `paper_broker` JSON and are not duplicated here.
    pub description: String,
    pub goal: String,
    pub hypothesis: String,
    pub leverage: f64,
    pub cost_model: crate::lab::CostModel,
    /// The cost profile this account trades on (56.2); empty reads `cost_model`.
    pub cost_profile: String,
    pub limits: crate::lab::Limits,
    pub kind: String,
    pub status: String,
    pub status_reason: String,
    pub finished_at: Option<i64>,
    /// The lab's current period (52.2); a reset opens the next.
    pub period: i64,
    /// The route this account leaves through (66.2/66.5): `None` the global
    /// default, `"direct"` no proxy, else a profile id.
    pub proxy_id: Option<String>,
    /// May the account go direct when its proxy fails (66.4)? Off by default.
    pub fallback_direct: bool,
    /// 69.3: whose account this is. `None` only on a pre-69.1 row a test
    /// seeded by hand; every scoped read stamps it.
    pub user_id: Option<i64>,
}

/// The row as `sqlx` reads it: named columns, because the lab model takes the
/// tuple past the sixteen fields a `FromRow` tuple can carry.
#[derive(sqlx::FromRow)]
struct AccountRow {
    id: String,
    label: String,
    platform: String,
    mode: String,
    group_name: String,
    tags: String,
    policy_note: String,
    secret_id: Option<String>,
    credential_source: Option<String>,
    login: Option<String>,
    trading_enabled: i64,
    created_at: i64,
    description: String,
    goal: String,
    hypothesis: String,
    leverage: f64,
    cost_model: String,
    cost_profile: String,
    limits: String,
    kind: String,
    status: String,
    status_reason: String,
    finished_at: Option<i64>,
    period: i64,
    proxy_id: Option<String>,
    fallback_direct: i64,
    user_id: Option<i64>,
}

fn stored(row: AccountRow) -> StoredAccount {
    StoredAccount {
        id: row.id,
        label: row.label,
        platform: row.platform,
        mode: row.mode,
        group_name: row.group_name,
        tags: serde_json::from_str(&row.tags).unwrap_or_default(),
        policy_note: row.policy_note,
        secret_id: row.secret_id,
        credential_source: row.credential_source,
        login: row.login,
        trading_enabled: row.trading_enabled != 0,
        created_at: row.created_at,
        description: row.description,
        goal: row.goal,
        hypothesis: row.hypothesis,
        leverage: row.leverage,
        // A broken value reads as the default for the response, but never
        // silently in the log: the trace says which account it is.
        cost_model: serde_json::from_str(&row.cost_model).unwrap_or_else(|error| {
            tracing::error!(%error, "the cost model of an account could not be read");
            Default::default()
        }),
        cost_profile: row.cost_profile,
        limits: serde_json::from_str(&row.limits).unwrap_or_default(),
        kind: row.kind,
        status: row.status,
        status_reason: row.status_reason,
        finished_at: row.finished_at,
        period: row.period,
        proxy_id: row.proxy_id,
        fallback_direct: row.fallback_direct != 0,
        user_id: row.user_id,
    }
}

const COLUMNS: &str = "id, label, platform, mode, group_name, tags, policy_note, secret_id, \
                       credential_source, login, trading_enabled, created_at, description, goal, \
                       hypothesis, leverage, cost_model, cost_profile, limits, kind, status, \
                       status_reason, finished_at, period, proxy_id, fallback_direct, user_id";

/// The wire shape: no `secret_id`, only whether one exists.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub platform: String,
    pub mode: String,
    pub group_name: String,
    pub tags: Vec<String>,
    pub policy_note: String,
    pub has_secret: bool,
    /// 73.18: the data source id this account reuses, if linked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_source: Option<String>,
    pub trading_enabled: bool,
    pub created_at: i64,
    // The lab model (52.1).
    pub description: String,
    pub goal: String,
    pub hypothesis: String,
    pub leverage: f64,
    pub cost_model: crate::lab::CostModel,
    pub cost_profile: String,
    pub limits: crate::lab::Limits,
    pub kind: String,
    pub status: String,
    pub status_reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub period: i64,
    // cTrader accounts only (50.1): read from the stored secret, never echoed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// 74.4: the cTrader broker name learned during the handshake, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<i64>,
    /// The route (66.5): the stored choice, the label a human reads and the
    /// profile it resolves to.
    pub proxy_id: Option<String>,
    pub fallback_direct: bool,
    pub proxy_name: String,
    pub proxy_used: Option<String>,
}

impl From<StoredAccount> for AccountView {
    fn from(account: StoredAccount) -> Self {
        AccountView {
            id: account.id,
            label: account.label,
            platform: account.platform,
            mode: account.mode,
            group_name: account.group_name,
            tags: visible_tags(&account.tags),
            policy_note: account.policy_note,
            has_secret: account.secret_id.is_some(),
            credential_source: account.credential_source,
            trading_enabled: account.trading_enabled,
            created_at: account.created_at,
            description: account.description,
            goal: account.goal,
            hypothesis: account.hypothesis,
            leverage: account.leverage,
            cost_model: account.cost_model,
            cost_profile: account.cost_profile,
            limits: account.limits,
            kind: account.kind,
            status: account.status,
            status_reason: account.status_reason,
            finished_at: account.finished_at,
            period: account.period,
            proxy_id: account.proxy_id,
            fallback_direct: account.fallback_direct,
            proxy_name: String::new(),
            proxy_used: None,
            connected: None,
            environment: None,
            login: None,
            broker: None,
            expires_at: None,
            last_ok: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub label: String,
    pub platform: String,
    pub mode: String,
    #[serde(default)]
    pub group_name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub policy_note: String,
    /// Stored encrypted; omitted for an account with no credential yet. A
    /// string is the platform adapter's own format; a cTrader account takes
    /// the field object (`client_id`, `client_secret`, `access_token`, …).
    #[serde(default)]
    pub credential: Option<Value>,
    /// 73.18: reuse a cTrader data source credential instead of pasting one.
    #[serde(default)]
    pub credential_source: Option<String>,
    /// 73.18: chosen cTrader login for a linked account.
    #[serde(default)]
    pub login: Option<String>,
    #[serde(default)]
    pub trading_enabled: bool,
    /// An explicit acknowledgement is required to enable trading on `live`.
    #[serde(default)]
    pub confirm_live: bool,
    /// Paper accounts (44.2): starting balance, currency and accounting mode.
    #[serde(default)]
    pub starting_balance: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub accounting: Option<String>,
    /// The lab model (52.1); every field is optional and a paper account
    /// created without them is an active human idea with no costs or limits.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub hypothesis: String,
    #[serde(default)]
    pub leverage: f64,
    #[serde(default)]
    pub cost_model: Option<crate::lab::CostModel>,
    /// The cost profile of 56.2; empty means the account's own `costModel`.
    #[serde(default)]
    pub cost_profile: Option<String>,
    #[serde(default)]
    pub limits: Option<crate::lab::Limits>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    /// 52.6: the MCP token that owns an agent-made lab account. Not an HTTP
    /// field: the owner is set by the tool that creates the account, so the
    /// row is never briefly ownerless and never unmetered.
    #[serde(skip)]
    pub lab_owner: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub group_name: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub policy_note: Option<String>,
    /// Replaces the stored credential; the old secret row is deleted. A string
    /// is the platform adapter's format, an object a cTrader field set.
    #[serde(default)]
    pub credential: Option<Value>,
    #[serde(default)]
    pub trading_enabled: Option<bool>,
    #[serde(default)]
    pub confirm_live: bool,
    /// A cTrader account's chosen `traderLogin`, usually picked from the list
    /// `POST /api/accounts/:id/test` returned (50.1/50.2).
    #[serde(default)]
    pub login: Option<String>,
    /// The lab model (52.1); omitted fields keep the stored value.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub hypothesis: Option<String>,
    #[serde(default)]
    pub leverage: Option<f64>,
    #[serde(default)]
    pub cost_model: Option<crate::lab::CostModel>,
    /// The cost profile of 56.2; omitted keeps, `""` goes back to the
    /// account's own `costModel`.
    #[serde(default)]
    pub cost_profile: Option<String>,
    #[serde(default)]
    pub limits: Option<crate::lab::Limits>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    /// The route (66.5): omitted keeps the stored one, `""` puts the global
    /// default back, `"direct"` or a profile id picks one. A live account's
    /// change needs `pin`.
    #[serde(default)]
    pub proxy_id: Option<String>,
    /// May the account go direct when its proxy fails (66.4)? A live account's
    /// change needs `pin` too.
    #[serde(default)]
    pub fallback_direct: Option<bool>,
    #[serde(default)]
    pub pin: Option<String>,
    /// 52.6: the MCP token that owns an agent-made lab account. Not an HTTP
    /// field: the owner is set by the tool that creates the account, so the
    /// row is never briefly ownerless and never unmetered.
    #[serde(skip)]
    pub lab_owner: Option<String>,
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn validate(label: &str, platform: &str, mode: &str) -> Result<(), ApiError> {
    if label.trim().is_empty() {
        return Err(bad("`label` is required"));
    }
    if platform.trim().is_empty() {
        return Err(bad("`platform` is required"));
    }
    if !MODES.contains(&mode) {
        return Err(bad("`mode` must be demo, live or prop"));
    }
    Ok(())
}

/// The lab model's own guard (52.1): a fixed kind and status, a sane leverage,
/// and a cost/limit object that parses to what the fills and the order guard
/// will read.
fn check_lab(
    leverage: f64,
    cost: &crate::lab::CostModel,
    limits: &crate::lab::Limits,
    kind: &str,
    status: &str,
) -> Result<(), ApiError> {
    if !crate::lab::KINDS.contains(&kind) {
        return Err(bad(format!(
            "`kind` must be one of {}, not {kind:?}",
            crate::lab::KINDS.join(", ")
        )));
    }
    if !crate::lab::STATUSES.contains(&status) {
        return Err(bad(format!(
            "`status` must be one of {}, not {status:?}",
            crate::lab::STATUSES.join(", ")
        )));
    }
    if !leverage.is_finite() || leverage < 0.0 {
        return Err(bad("`leverage` must be zero or positive"));
    }
    cost.check().map_err(bad)?;
    limits.check().map_err(bad)?;
    Ok(())
}

/// Live is the one mode that cannot be enabled by a stray boolean: the request
/// must say so explicitly (39.2).
fn live_guard(mode: &str, trading_enabled: bool, confirm_live: bool) -> Result<(), ApiError> {
    if mode != "demo" && trading_enabled && !confirm_live {
        return Err(bad(
            "enabling trading on a live or prop account requires `confirmLive: true`",
        ));
    }
    Ok(())
}

fn new_id() -> String {
    // 16 random bytes, hex, the same shape as a secret id. An id must be
    // unique, not secret: if `/dev/urandom` is unreadable, time plus pid will
    // do, and the primary key rejects a collision.
    use std::io::Read;
    let mut bytes = [0_u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok()
    {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("acct-{nanos}-{}", std::process::id())
}

async fn fetch(
    pool: &SqlitePool,
    user_id: Option<i64>,
    id: &str,
) -> Result<Option<StoredAccount>, ApiError> {
    // `Some` is the caller's scope (69.3); `None` only for server-side paths
    // that act on an account the admission layer already vetted.
    let row: Option<AccountRow> = match user_id {
        Some(user_id) => sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM accounts WHERE id = ? AND user_id = ?"
        ))
        .bind(id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map_err(ApiError::internal)?,
        None => sqlx::query_as(&format!("SELECT {COLUMNS} FROM accounts WHERE id = ?"))
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(ApiError::internal)?,
    };
    Ok(row.map(stored))
}

pub(crate) async fn require(
    pool: &SqlitePool,
    user_id: Option<i64>,
    id: &str,
) -> Result<StoredAccount, ApiError> {
    fetch(pool, user_id, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such account"))
}

/// The acting user for an accounts handler (69.3).
async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<AccountView>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows: Vec<AccountRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM accounts WHERE user_id = ? ORDER BY created_at, id"
    ))
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    // One read of the defaults and every profile name for the whole page.
    let labels = crate::net::labels(&state).await;
    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        views.push(view_with(&state, stored(row), &labels).await);
    }
    Ok(Json(views))
}

pub async fn get_one(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = require(&state.pool, Some(user_id), &id).await?;
    Ok(Json(view(&state, account).await))
}

/// The paper broker a `platform: "paper"` account starts with (44.2).
fn paper_broker(
    id: &str,
    label: &str,
    balance: Option<f64>,
    currency: Option<&str>,
    accounting: Option<&str>,
) -> Result<PaperBroker, ApiError> {
    let balance = balance
        .filter(|balance| balance.is_finite() && *balance > 0.0)
        .ok_or_else(|| bad("a paper account needs a positive `startingBalance`"))?;
    let mode = match accounting.unwrap_or("netting") {
        "hedging" => AccountingMode::Hedging,
        "netting" => AccountingMode::Netting,
        other => {
            return Err(bad(format!(
                "`accounting` must be hedging or netting, not {other:?}"
            )))
        }
    };
    let mut broker = match mode {
        AccountingMode::Hedging => PaperBroker::hedging(id, label, balance),
        AccountingMode::Netting => PaperBroker::netting(id, label, balance),
    };
    broker.set_currency(currency.unwrap_or("USD").trim().to_uppercase().as_str());
    Ok(broker)
}

/// The credential as it goes into the secret store.
///
/// A string is the platform adapter's own format and is stored untouched. An
/// object is validated: for cTrader it must parse as a credential and agree
/// with the account's mode, so the stored environment and the card cannot
/// disagree.
fn credential_text(
    platform: &str,
    mode: &str,
    credential: &Value,
    gateway_nets: &str,
) -> Result<String, ApiError> {
    if platform == "mt5" {
        if mode != "demo" && mode != "live" {
            return Err(bad("an mt5 account's mode must be demo or live"));
        }
        if credential.is_string() {
            return Err(bad(
                "an mt5 gateway credential must be an object with url, token and account",
            ));
        }
        let Some(fields) = credential.as_object() else {
            return Err(bad("`credential` must be a string or an object"));
        };
        let credentials =
            crate::gateway_broker::GatewayCredentials::from_fields(fields).map_err(bad)?;
        crate::gateway_broker::validate_gateway_url(&credentials.url, gateway_nets).map_err(
            |(code, message)| {
                ApiError::new(StatusCode::BAD_REQUEST, code, format!("{code}: {message}"))
            },
        )?;
        return serde_json::to_string(&credentials)
            .map_err(|error| bad(format!("could not encode gateway credential: {error}")));
    }
    if let Some(text) = credential.as_str() {
        return Ok(text.to_owned());
    }
    let Some(fields) = credential.as_object() else {
        return Err(bad("`credential` must be a string or an object"));
    };
    if platform != "ctrader" {
        return Ok(Value::Object(fields.clone()).to_string());
    }
    if mode != "demo" && mode != "live" {
        return Err(bad("a cTrader account's mode must be demo or live"));
    }
    let mut fields = fields.clone();
    if !fields.contains_key("environment") {
        fields.insert("environment".to_owned(), json!(mode));
    }
    let credentials = ctrader::Credentials::from_fields(&fields).map_err(bad)?;
    if credentials.environment.as_str() != mode {
        return Err(bad(format!(
            "the credential is {} but the account mode is {mode}",
            credentials.environment.as_str()
        )));
    }
    Ok(Value::Object(credentials.to_fields(None)).to_string())
}

/// The stored field object of an account, when it has one and the store is on.
pub(crate) async fn credential_fields(
    state: &AppState,
    account: &StoredAccount,
) -> Option<Map<String, Value>> {
    if let Some(source_id) = account.credential_source.as_deref() {
        let user_id = account.user_id?;
        let row = crate::sources::one(&state.pool, user_id, source_id)
            .await
            .ok()??;
        let mut fields = crate::sources::credential(state, &row).await.ok()??;
        // 73.18: environment follows the account mode and login is the
        // account's own; the source's own login/account pick stays untouched.
        fields.insert("environment".to_owned(), json!(account.mode));
        fields.remove("account_id");
        match account.login.as_deref() {
            Some(login) => {
                fields.insert("login".to_owned(), json!(login));
            }
            None => {
                fields.remove("login");
            }
        }
        return Some(fields);
    }
    let secret_id = account.secret_id.as_deref()?;
    let store = state.secrets()?;
    let text = store.get(account.user_id, secret_id).await.ok()??;
    serde_json::from_str(&text).ok()
}

/// A row plus what only its secret knows (50.1). The secret is read on the
/// server and never leaves it: the view carries `hasSecret` and metadata.
pub(crate) async fn view(state: &AppState, account: StoredAccount) -> AccountView {
    let labels = crate::net::labels(state).await;
    view_with(state, account, &labels).await
}

/// The same with the proxy names already read (a list pass reads them once).
pub(crate) async fn view_with(
    state: &AppState,
    account: StoredAccount,
    labels: &crate::net::Labels,
) -> AccountView {
    let mut view = AccountView::from(account.clone());
    (view.proxy_name, view.proxy_used) = crate::net::describe(labels, view.proxy_id.as_deref());
    if account.platform != "ctrader" {
        return view;
    }
    let Some(fields) = credential_fields(state, &account).await else {
        return view;
    };
    let Ok(credentials) = ctrader::Credentials::from_fields(&fields) else {
        return view;
    };
    view.connected = Some(
        !credentials.tokens.access_token.is_empty() || !credentials.tokens.refresh_token.is_empty(),
    );
    view.environment = Some(credentials.environment.as_str().to_owned());
    view.login = account.login.clone().or_else(|| credentials.login.clone());
    view.broker = fields
        .get("broker")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    view.expires_at = credentials.expires_at;
    view.last_ok = fields.get("last_ok").and_then(Value::as_i64);
    view
}

/// 74.4: the signed-in user's trading accounts and their broker balances for
/// `/api/trading/state`. Never a secret, token or password: only metadata and
/// numeric readings; a disconnected account has null readings, not zeros.
pub(crate) async fn state_accounts(
    state: &AppState,
    user_id: Option<i64>,
) -> Result<Vec<Value>, ApiError> {
    let Some(user_id) = user_id else {
        return Ok(Vec::new());
    };
    let rows: Vec<AccountRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM accounts WHERE user_id = ? ORDER BY created_at, id"
    ))
    .bind(user_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let labels = crate::net::labels(state).await;
    let store = BrokerStore::new(state.pool.clone());
    let conversion_ttl = crate::liveness::conversion_ttl(state).await;
    let now = state.clock_now();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let view = view_with(state, stored(row), &labels).await;
        let mut balance: Option<oc_core::broker::Balance> = None;
        let mut currency: Option<String> = None;
        let mut connected = false;
        let last_update;
        if view.platform == "paper" {
            if let Ok(cell) = state.paper().broker(&store, &view.id).await {
                let mut broker = cell.lock().await;
                broker.set_freshness_time(now);
                broker.set_conversion_ttl(conversion_ttl);
                balance = broker.balance(&view.id);
                currency = Some(broker.currency().to_owned());
                connected = balance.is_some();
            }
            last_update = sqlx::query_scalar("SELECT updated_at FROM paper_broker WHERE id = ?")
                .bind(&view.id)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?
                .flatten();
        } else {
            connected = match view.platform.as_str() {
                "ctrader" => {
                    let not_expired = view
                        .expires_at
                        .is_none_or(|expires| expires > crate::now_seconds());
                    view.connected == Some(true) && not_expired
                }
                _ => view.has_secret,
            };
            last_update = view.last_ok;
            if let Some(cell) = state.broker_adapters().peek(&view.id) {
                let entry = cell.lock().expect("adapter lock");
                balance = entry.adapter.balance(&entry.venue_account);
                currency = entry
                    .adapter
                    .accounts()
                    .into_iter()
                    .find(|account| account.id == entry.venue_account)
                    .or_else(|| entry.adapter.accounts().into_iter().next())
                    .map(|account| account.currency);
            }
        }
        let mut status = "connected";
        let mut status_reason = String::new();
        if !view.trading_enabled {
            status = "disabled";
            status_reason = format!("Trading is off for {}", view.label);
        } else {
            match view.platform.as_str() {
                "paper" => {}
                "ctrader" => {
                    let not_expired = view
                        .expires_at
                        .is_none_or(|expires| expires > crate::now_seconds());
                    if view.connected != Some(true) {
                        status = "unlinked";
                        status_reason = "cTrader is not linked".to_owned();
                    } else if !not_expired {
                        status = "unlinked";
                        status_reason = "cTrader session has expired".to_owned();
                    }
                }
                _ => {
                    if !view.has_secret {
                        status = "unlinked";
                        status_reason = "Account is not linked".to_owned();
                    }
                }
            }
            if status == "connected" {
                if let Some(reason) = state.broker_adapters().unavailable(&view.id) {
                    status = "unavailable";
                    status_reason = reason;
                }
            }
        }
        out.push(json!({
            "id": view.id,
            "label": view.label,
            "platform": view.platform,
            "broker": view.broker,
            "mode": view.mode,
            "login": view.login,
            "currency": currency,
            "balance": balance.as_ref().map(|row| row.balance),
            "equity": balance.as_ref().map(|row| row.equity),
            "marginUsed": balance.as_ref().map(|row| row.margin_used),
            "freeMargin": balance.as_ref().map(|row| row.free_margin),
            "connected": connected,
            "tradingEnabled": view.trading_enabled,
            "status": status,
            "statusReason": status_reason,
            "lastUpdate": last_update,
        }));
    }
    Ok(out)
}

/// Make `fields` the account's new secret: a fresh row, the row repointed, the
/// old secret deleted. A crash between the steps leaves an orphan, never a
/// dangling pointer.
pub(crate) async fn store_fields(
    state: &AppState,
    user_id: Option<i64>,
    account_id: &str,
    fields: Map<String, Value>,
) -> Result<(), ApiError> {
    let linked = require(&state.pool, user_id, account_id).await?;
    if let Some(source_id) = linked.credential_source.clone() {
        let owner = linked.user_id.ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the linked account has no owner",
            )
        })?;
        if let Some(login) = fields.get("login").and_then(Value::as_str) {
            update_account_login(state, Some(owner), account_id, Some(login)).await?;
        }
        let source = crate::sources::one(&state.pool, owner, &source_id)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| bad("the linked cTrader data source is gone"))?;
        let mut source_fields = crate::sources::credential(state, &source)
            .await
            .map_err(bad)?
            .ok_or_else(|| bad("the cTrader data source has no stored credential"))?;
        for key in ["access_token", "refresh_token", "expires_at", "last_ok"] {
            if let Some(value) = fields.get(key) {
                source_fields.insert(key.to_owned(), value.clone());
            }
        }
        crate::sources::store_fields(state, owner, &source_id, source_fields)
            .await
            .map_err(ApiError::internal)?;
        return Ok(());
    }
    let store = state
        .secrets()
        .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
    let fresh = store
        .put(user_id, &Value::Object(fields).to_string())
        .await
        .map_err(ApiError::internal)?;
    let old: Option<(Option<String>,)> = match user_id {
        Some(user_id) => {
            sqlx::query_as("SELECT secret_id FROM accounts WHERE id = ? AND user_id = ?")
                .bind(account_id)
                .bind(user_id)
                .fetch_optional(&state.pool)
                .await
                .map_err(ApiError::internal)?
        }
        None => sqlx::query_as("SELECT secret_id FROM accounts WHERE id = ?")
            .bind(account_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?,
    };
    let updated = match user_id {
        Some(user_id) => {
            sqlx::query("UPDATE accounts SET secret_id = ? WHERE id = ? AND user_id = ?")
                .bind(&fresh)
                .bind(account_id)
                .bind(user_id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?
        }
        None => sqlx::query("UPDATE accounts SET secret_id = ? WHERE id = ?")
            .bind(&fresh)
            .bind(account_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?,
    };
    if updated.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such account",
        ));
    }
    if let Some(Some(old)) = old.map(|(id,)| id) {
        store
            .delete(user_id, &old)
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceBody {
    /// `deposit`, `withdraw` (or `withdrawal`) or `reset`.
    pub kind: String,
    pub amount: f64,
}

/// `POST /api/accounts/:id/balance` (52.2): a deposit, a withdrawal or a
/// reset. Each is a row of the equity record, and a reset opens a new period.
pub async fn balance(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<BalanceBody>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = require(&state.pool, Some(user_id), &id).await?;
    if account.platform != "paper" {
        return Err(bad("only a paper account has a lab balance"));
    }
    if account.status == "finished" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_finished",
            "the account is finished: its balance is part of its report",
        ));
    }
    if !body.amount.is_finite() || body.amount <= 0.0 {
        return Err(bad("`amount` must be positive"));
    }
    let kind = match body.kind.as_str() {
        "deposit" => "deposit",
        "withdraw" | "withdrawal" => "withdrawal",
        "reset" => "reset",
        other => return Err(bad(format!("unknown balance kind {other:?}"))),
    };

    let store = BrokerStore::new(state.pool.clone());
    let cell = state.paper().broker(&store, &id).await?;
    // The lock covers the write: a concurrent place that snapshotted the old
    // book must not save after the reset and undo it in `paper_broker`.
    let mut broker = cell.lock().await;
    match kind {
        "reset" => broker
            .reset(body.amount)
            .map_err(crate::trading_api::broker_error)?,
        "withdrawal" => {
            let current = broker
                .balance(&id)
                .map(|balance| balance.balance)
                .unwrap_or_default();
            if body.amount > current {
                return Err(bad("the withdrawal is larger than the balance"));
            }
        }
        _ => {}
    }
    if kind != "reset" {
        let delta = if kind == "deposit" {
            body.amount
        } else {
            -body.amount
        };
        broker.adjust_balance(delta);
    }
    let balance = broker
        .balance(&id)
        .ok_or_else(|| bad("no such paper broker"))?;
    let period = account.period + i64::from(kind == "reset");

    // One transaction: the book, the period and the row land together, so a
    // crash cannot leave a bumped period with no `reset` row (or the reverse).
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    store
        .save_in(&mut tx, &id, &broker)
        .await
        .map_err(ApiError::internal)?;
    if kind == "reset" {
        sqlx::query("UPDATE accounts SET period = period + 1 WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }
    sqlx::query(
        "INSERT INTO lab_equity (account_id, ts, period, kind, balance, equity, user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(state.clock_now())
    .bind(period)
    .bind(kind)
    .bind(balance.balance)
    .bind(balance.equity)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;
    tx.commit().await.map_err(ApiError::internal)?;
    drop(broker);

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.balance",
        &id,
        json!({ "kind": kind, "amount": body.amount }),
        "ok",
    )
    .await;
    state.resource_changed(crate::mcp_resources::account_uri(&id));
    state.resource_changed(crate::mcp_resources::equity_uri(&id));
    let updated = require(&state.pool, Some(user_id), &id).await?;
    Ok(Json(view(&state, updated).await))
}

pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    validate(&body.label, &body.platform, &body.mode)?;
    let paper = body.platform.trim() == "paper";
    // A paper account is a trading account by definition; live still needs the
    // explicit acknowledgement.
    let trading_enabled = body.trading_enabled || paper;
    live_guard(&body.mode, trading_enabled, body.confirm_live)?;

    let requested_source = body
        .credential_source
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let credential_source = match requested_source {
        Some(source_id) => {
            if body.platform.trim() != "ctrader" {
                return Err(bad("`credentialSource` is only for cTrader accounts"));
            }
            if body.credential.is_some() {
                return Err(bad(
                    "send either `credential` or `credentialSource`, not both",
                ));
            }
            let source = crate::sources::one(&state.pool, user_id, source_id)
                .await
                .map_err(ApiError::internal)?
                .ok_or_else(|| bad("no such cTrader data source"))?;
            if source.kind != "ctrader" {
                return Err(bad("`credentialSource` must name a cTrader data source"));
            }
            if source.environment != body.mode {
                return Err(bad(format!(
                    "the data source environment is {} but the account mode is {}",
                    source.environment, body.mode
                )));
            }
            if crate::sources::credential(&state, &source)
                .await
                .map_err(bad)?
                .is_none()
            {
                return Err(bad("the cTrader data source has no stored credential"));
            }
            Some(source_id.to_owned())
        }
        None => None,
    };

    let secret_id = match body.credential.as_ref() {
        Some(credential) => {
            let store = state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
            let text = credential_text(
                body.platform.trim(),
                &body.mode,
                credential,
                &state.gateway_plain_nets,
            )?;
            Some(
                store
                    .put(Some(user_id), &text)
                    .await
                    .map_err(ApiError::internal)?,
            )
        }
        None => None,
    };

    let id = new_id();
    let cost_model = body.cost_model.clone().unwrap_or_default();
    let cost_profile =
        crate::costs::check_profile(&state, user_id, body.cost_profile.as_deref().unwrap_or(""))
            .await?;
    let limits = body.limits.clone().unwrap_or_default();
    let kind = body.kind.clone().unwrap_or_else(|| "human".to_owned());
    let status = body.status.clone().unwrap_or_else(|| "active".to_owned());
    check_lab(body.leverage, &cost_model, &limits, &kind, &status)?;

    // Validate and build the broker before the account row exists, so a bad
    // starting balance or accounting mode leaves nothing behind.
    let mut broker = paper
        .then(|| {
            paper_broker(
                &id,
                body.label.trim(),
                body.starting_balance,
                body.currency.as_deref(),
                body.accounting.as_deref(),
            )
        })
        .transpose()?;
    if let Some(broker) = broker.as_mut() {
        broker.set_costs(cost_model.clone());
        broker.set_leverage(body.leverage);
    }

    let login = body
        .login
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let tags = serde_json::to_string(&visible_tags(&body.tags)).expect("tags serialise");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         secret_id, credential_source, login, trading_enabled, created_at, description, goal, \
         hypothesis, leverage, cost_model, cost_profile, limits, kind, status, lab_owner, \
         user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(body.label.trim())
    .bind(body.platform.trim())
    .bind(&body.mode)
    .bind(&body.group_name)
    .bind(tags)
    .bind(&body.policy_note)
    .bind(&secret_id)
    .bind(&credential_source)
    .bind(&login)
    .bind(i64::from(trading_enabled))
    .bind(state.clock_now())
    .bind(&body.description)
    .bind(&body.goal)
    .bind(&body.hypothesis)
    .bind(body.leverage)
    .bind(serde_json::to_string(&cost_model).expect("cost model serialises"))
    .bind(&cost_profile)
    .bind(serde_json::to_string(&limits).expect("limits serialise"))
    .bind(&kind)
    .bind(&status)
    .bind(&body.lab_owner)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if let Some(broker) = broker {
        // The broker row id and the account row id agree: one JSON row per
        // account is what a restart restores from.
        BrokerStore::new(state.pool.clone())
            .save(&id, &broker)
            .await
            .map_err(ApiError::internal)?;
        state.paper().insert(&id, broker).await;
    }

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.create",
        &id,
        json!({
            "label": body.label,
            "platform": body.platform,
            "mode": body.mode,
            "costProfile": cost_profile,
        }),
        "ok",
    )
    .await;
    state.resource_changed(crate::mcp_resources::account_uri(&id));
    state.resource_list_changed();
    let created = require(&state.pool, Some(user_id), &id).await?;
    Ok(Json(view(&state, created).await))
}

pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<AccountView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = require(&state.pool, Some(user_id), &id).await?;
    if current.status == "finished" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_finished",
            "the account is finished and read-only",
        ));
    }
    // 56.2: the cost numbers an account reports are the owner's decision. A
    // bearer token is an agent whose result those numbers move, so setting
    // them (either field) needs the same password session as a route.
    if body.cost_profile.is_some() || body.cost_model.is_some() {
        crate::costs::session_only(auth.as_ref().map(|Extension(info)| info))?;
    }
    // The broker an account runs is fixed at creation: changing it here would
    // swap the adapter under existing positions, and would let a label decide
    // the trade guard.
    if body
        .platform
        .as_deref()
        .is_some_and(|platform| platform.trim() != current.platform)
    {
        return Err(bad("`platform` cannot change after creation"));
    }
    let label = body.label.unwrap_or(current.label);
    let platform = current.platform;
    let mode_changed = body
        .mode
        .as_deref()
        .is_some_and(|mode| mode != current.mode);
    let mode = body.mode.unwrap_or(current.mode);
    let trading_enabled = body.trading_enabled.unwrap_or(current.trading_enabled);
    validate(&label, &platform, &mode)?;
    live_guard(&mode, trading_enabled, body.confirm_live)?;
    if let Some(source_id) = current.credential_source.as_deref() {
        if body.credential.is_some() {
            return Err(bad(
                "this account uses the data source credential; change it at the source",
            ));
        }
        let owner = current.user_id.unwrap_or(user_id);
        let source = crate::sources::one(&state.pool, owner, source_id)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| bad("the linked cTrader data source is gone"))?;
        if source.environment != mode {
            return Err(bad(format!(
                "the data source environment is {} but the account mode is {mode}",
                source.environment
            )));
        }
    }

    // 66.5: the route is the one field of an account that decides where money
    // leaves from. A bearer token may trade, it may not move a live account to
    // another exit address: that is the owner at the keyboard, with the PIN.
    // A credential swap under an existing route is the two-step form of the
    // same thing: set the route while the account looks simulated, then point
    // it at a live pair. Gate it as a route change too.
    let route_change = body.proxy_id.is_some()
        || body.fallback_direct.is_some()
        || (body.credential.is_some() && (current.proxy_id.is_some() || current.fallback_direct));
    if route_change {
        crate::proxies::session_only(auth.as_ref().map(|Extension(info)| info))?;
        // A patch that swaps the credential in the same request could turn a
        // demo pair into a live one, so `simulated` cannot be believed: gate it.
        let simulated = body.credential.is_none()
            && crate::trading_api::simulated(&state, &platform, &id, current.secret_id.as_deref())
                .await?;
        if !simulated {
            let Some(pin) = body.pin.clone() else {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "pin_required",
                    "a live account's route needs the PIN",
                ));
            };
            let ip = crate::auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
            let pin_owner =
                crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
            if let Err(error) = crate::trading::check_pin(&state, ip, pin_owner, pin).await {
                // A guess against a route change leaves a trace even though
                // the row was not touched (66.5).
                log(
                    &state,
                    auth.as_ref().map(|Extension(info)| info),
                    "account.route_denied",
                    &id,
                    json!({ "proxyId": body.proxy_id }),
                    "denied",
                )
                .await;
                return Err(error);
            }
        }
    }
    let proxy_id = match body.proxy_id.as_deref() {
        Some(value) => crate::sources::check_proxy(&state, user_id, Some(value)).await?,
        None => current.proxy_id.clone(),
    };
    let fallback_direct = body.fallback_direct.unwrap_or(current.fallback_direct);

    let mut secret_id = current.secret_id.clone();
    let mut replaced = None;
    if let Some(credential) = body.credential.as_ref() {
        let store = state
            .secrets()
            .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
        let text = credential_text(&platform, &mode, credential, &state.gateway_plain_nets)?;
        let fresh = store
            .put(Some(user_id), &text)
            .await
            .map_err(ApiError::internal)?;
        replaced = secret_id.replace(fresh);
    }
    let tags_list = match body.tags {
        Some(tags) => visible_tags(&tags),
        None => visible_tags(&current.tags),
    };
    let tags = serde_json::to_string(&tags_list).expect("tags serialise");
    let next_login = body
        .login
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| current.login.clone());
    let description = body.description.unwrap_or(current.description);
    let goal = body.goal.unwrap_or(current.goal);
    let hypothesis = body.hypothesis.unwrap_or(current.hypothesis);
    let leverage = body.leverage.unwrap_or(current.leverage);
    let cost_model_changed = body.cost_model.is_some();
    let cost_model = body.cost_model.unwrap_or(current.cost_model);
    let cost_profile = match body.cost_profile {
        Some(value) => crate::costs::check_profile(&state, user_id, &value).await?,
        None => current.cost_profile.clone(),
    };
    if platform != "paper" && !cost_profile.is_empty() {
        return Err(bad(
            "`costProfile` applies to a paper account: a live account's costs are its broker's",
        ));
    }
    let limits = body.limits.unwrap_or(current.limits);
    let kind = body.kind.unwrap_or(current.kind);
    let status = body.status.unwrap_or(current.status);
    check_lab(leverage, &cost_model, &limits, &kind, &status)?;

    sqlx::query(
        "UPDATE accounts SET label = ?, platform = ?, mode = ?, group_name = ?, tags = ?, \
         policy_note = ?, secret_id = ?, login = ?, trading_enabled = ?, description = ?, goal = ?, \
         hypothesis = ?, leverage = ?, cost_model = ?, cost_profile = ?, limits = ?, \
         kind = ?, status = ?, proxy_id = ?, fallback_direct = ? WHERE id = ? AND user_id = ?",
    )
    .bind(label.trim())
    .bind(platform.trim())
    .bind(&mode)
    .bind(body.group_name.unwrap_or(current.group_name))
    .bind(tags)
    .bind(body.policy_note.unwrap_or(current.policy_note))
    .bind(&secret_id)
    .bind(&next_login)
    .bind(i64::from(trading_enabled))
    .bind(&description)
    .bind(&goal)
    .bind(&hypothesis)
    .bind(leverage)
    .bind(serde_json::to_string(&cost_model).expect("cost model serialises"))
    .bind(&cost_profile)
    .bind(serde_json::to_string(&limits).expect("limits serialise"))
    .bind(&kind)
    .bind(&status)
    .bind(&proxy_id)
    .bind(i64::from(fallback_direct))
    .bind(&id)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // A live broker keeps the old costs until it is told (52.3); the row is
    // the source of truth on the next load either way.
    if platform == "paper" {
        let store = BrokerStore::new(state.pool.clone());
        if let Ok(cell) = state.paper().broker(&store, &id).await {
            let mut broker = cell.lock().await;
            broker.set_costs(cost_model.clone());
            broker.set_leverage(leverage);
        }
    }

    // 72.1: a replaced credential or changed login invalidates the cached
    // adapter built from the old secret.
    if body.credential.is_some() || body.login.is_some() || mode_changed {
        state.broker_adapters().forget(&id);
    }

    // Only after the row points at the new secret: a crash between the two
    // leaves an orphan, never a dangling pointer.
    if let (Some(old), Some(store)) = (replaced, state.secrets()) {
        store
            .delete(current.user_id, &old)
            .await
            .map_err(ApiError::internal)?;
    }

    // The picker writes `login` alone: it is metadata (its own column for
    // linked accounts, and the secret field for a pasted pair), not a
    // credential replacement, so the stored pair stays as it is.
    if let (Some(login), "ctrader") = (body.login.as_deref(), platform.as_str()) {
        let fresh = require(&state.pool, Some(user_id), &id).await?;
        if fresh.credential_source.is_none() {
            if let Some(mut fields) = credential_fields(&state, &fresh).await {
                fields.insert("login".to_owned(), json!(login.trim()));
                store_fields(&state, Some(user_id), &id, fields).await?;
            }
        }
    }

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.update",
        &id,
        json!({
            "label": label,
            "platform": platform,
            "mode": mode,
            "tradingEnabled": trading_enabled,
            "credentialReplaced": body.credential.is_some(),
            // The route the account left through after this change; never a
            // password or the PIN (66.5).
            "proxyId": proxy_id,
            "fallbackDirect": fallback_direct,
            "costProfile": cost_profile,
            "costModelChanged": cost_model_changed,
        }),
        "ok",
    )
    .await;
    state.resource_changed(crate::mcp_resources::account_uri(&id));
    state.resource_changed(crate::mcp_resources::equity_uri(&id));
    let updated = require(&state.pool, Some(user_id), &id).await?;
    Ok(Json(view(&state, updated).await))
}

/// Every non-journal table keyed by an account id (70.25). `trades` stay by
/// design and `audit` is append-only; the test in `tests/accounts.rs` fails
/// when the schema gains another `account_id` table without a cleanup.
const ACCOUNT_ROWS: &[&str] = &[
    "agent_modes",
    "broker_events",
    "broker_unknown_orders",
    "import_rows",
    "lab_equity",
    "lab_journal",
    "order_drafts",
    "reconciliations",
    "trade_manager",
];

/// Delete the rows an account owns before its `accounts` row goes. Used by
/// account deletion and by the lab quota rollback, so both leave no orphans.
pub(crate) async fn delete_account_rows(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    for table in ACCOUNT_ROWS {
        sqlx::query(&format!("DELETE FROM {table} WHERE account_id = ?"))
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn remove(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = require(&state.pool, Some(user_id), &id).await?;
    if account.status == "finished" {
        // The finished row is the report: its note and equity record cascade
        // away with it, so deleting one is not a normal account operation.
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_finished",
            "the account is finished: its report is kept",
        ));
    }
    delete_account_rows(&state.pool, &id)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM accounts WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.broker_adapters().forget(&id);
    if let (Some(secret_id), Some(store)) = (account.secret_id, state.secrets()) {
        store
            .delete(account.user_id, &secret_id)
            .await
            .map_err(ApiError::internal)?;
    }
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.delete",
        &id,
        json!({ "label": account.label }),
        "ok",
    )
    .await;
    state.resource_changed(crate::mcp_resources::account_uri(&id));
    state.resource_list_changed();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct TestResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The trader accounts the token can see, for the picker of 50.2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<ctrader::TraderAccount>>,
}

impl TestResult {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            accounts: None,
        }
    }
}

/// `POST /api/accounts/:id/test`: report reachability, never the credential.
pub async fn test(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<TestResult>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let account = require(&state.pool, Some(user_id), &id).await?;
    if account.platform == "ctrader" {
        return ctrader_test(state, auth, account).await;
    }
    if account.platform == "mt5" {
        return gateway_test(state, auth, account).await;
    }
    let Some(secret_id) = account.secret_id.clone() else {
        return Err(bad("this account has no stored credential"));
    };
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
    let mut adapter = factory(&account.platform, &credential).map_err(bad)?;

    // Drop the adapter (not `Send`) before the audit write awaits.
    let outcome = adapter.test_connection();
    drop(adapter);
    let result = match outcome {
        Ok(()) => TestResult {
            ok: true,
            error: None,
            accounts: None,
        },
        Err(error) => TestResult::failed(error),
    };
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.test",
        &id,
        json!({ "platform": account.platform, "ok": result.ok }),
        if result.ok { "ok" } else { "failed" },
    )
    .await;
    Ok(Json(result))
}

/// One cTrader account, or a clear refusal for any other platform.
pub(crate) async fn ctrader_account(
    pool: &SqlitePool,
    user_id: Option<i64>,
    id: &str,
) -> Result<StoredAccount, ApiError> {
    let account = require(pool, user_id, id).await?;
    if account.platform != "ctrader" {
        return Err(bad("this account is not a cTrader account"));
    }
    Ok(account)
}

/// The cTrader credentials the feed should use (50.1).
///
/// One per `ctrader` account that has a secret; the environment variables are
/// a first-run seed and are read only when no such account exists. The feed
/// itself is 31.x: this is the loader it will call, and the seam the env
/// fallback is tested through.
pub async fn ctrader_credentials(
    state: &AppState,
    lookup: impl Fn(&str) -> Option<String>,
) -> Vec<ctrader::Credentials> {
    // 69.11: the feed is one per box, so it is the owner's (docs/design/
    // ACCOUNTS.md). Another user's cTrader account must not become every
    // device's price source; with no owner row resolved there is nothing.
    let owner = crate::auth::resolve_owner(state).await.ok().flatten();
    let mut found = Vec::new();
    if let Some(user_id) = owner {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM accounts WHERE platform = 'ctrader' AND user_id = ? \
             ORDER BY created_at",
        )
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
        .unwrap_or_default();
        for id in rows {
            let Ok(account) = require(&state.pool, Some(user_id), &id).await else {
                continue;
            };
            let Some(fields) = credential_fields(state, &account).await else {
                continue;
            };
            if let Ok(credentials) = ctrader::Credentials::from_fields(&fields) {
                found.push(credentials);
            }
        }
    }
    if found.is_empty() {
        if let Some(seed) = ctrader::Credentials::from_lookup(lookup) {
            found.push(seed);
        }
    }
    found
}

/// `POST /api/accounts/:id/test` for a gateway account (72.3): the hello,
/// account list and snapshot handshake, never echoing the credential.
async fn gateway_test(
    state: AppState,
    auth: Option<Extension<AuthInfo>>,
    account: StoredAccount,
) -> Result<Json<TestResult>, ApiError> {
    let fields = credential_fields(&state, &account)
        .await
        .ok_or_else(|| bad("this account has no usable gateway credential"))?;
    let credentials =
        crate::gateway_broker::GatewayCredentials::from_fields(&fields).map_err(bad)?;
    let route = crate::net::route(&state, Some(&account.id)).await;
    let outcome = match crate::gateway_broker::GatewayBroker::open_with_nets(
        &credentials,
        &route,
        std::time::Duration::from_secs(10),
        &account.mode,
        None,
        &state.gateway_plain_nets,
    )
    .await
    {
        Ok(mut broker) => broker.test_connection(),
        Err(error) => Err(error.to_string()),
    };
    let result = match outcome {
        Ok(()) => TestResult {
            ok: true,
            error: None,
            accounts: None,
        },
        Err(error) => TestResult::failed(error),
    };
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.test",
        &account.id,
        json!({ "platform": account.platform, "ok": result.ok }),
        if result.ok { "ok" } else { "failed" },
    )
    .await;
    Ok(Json(result))
}

/// `POST /api/accounts/:id/test` for a cTrader account: the handshake of 50.1
/// over the real (or fake) venue, the trader accounts it can see, and a
/// refreshed pair written back before it is used.
async fn ctrader_test(
    state: AppState,
    auth: Option<Extension<AuthInfo>>,
    account: StoredAccount,
) -> Result<Json<TestResult>, ApiError> {
    let fields = credential_fields(&state, &account)
        .await
        .ok_or_else(|| bad("this account has no usable cTrader credential"))?;
    let credentials = ctrader::Credentials::from_fields(&fields).map_err(bad)?;
    let url = state.ctrader_url(credentials.environment);

    // A refresh kills the old pair on the server, so the new one is stored
    // inside the handshake, before it is used.
    // The refreshed pair lands under the same owner the test was scoped by:
    // an unowned row would be unreadable for him (69.7).
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let saving_state = state.clone();
    let saving_id = account.id.clone();
    let save: ctrader::SaveTokens = Arc::new(move |tokens, expires_at| {
        let state = saving_state.clone();
        let account_id = saving_id.clone();
        Box::pin(async move {
            // The account was scoped by `test` before this closure ran.
            let current = require(&state.pool, None, &account_id)
                .await
                .map_err(|error| error.to_string())?;
            let mut fields = credential_fields(&state, &current)
                .await
                .ok_or_else(|| "the cTrader credential is gone".to_owned())?;
            fields.insert("access_token".to_owned(), json!(tokens.access_token));
            fields.insert("refresh_token".to_owned(), json!(tokens.refresh_token));
            if let Some(expires_at) = expires_at {
                fields.insert("expires_at".to_owned(), json!(expires_at));
            }
            store_fields(&state, Some(user_id), &account_id, fields)
                .await
                .map_err(|error| error.to_string())
        })
    });

    let route = crate::net::route(&state, Some(&account.id)).await;
    let result = match ctrader::authorize(&url, &credentials, Some(save), &route).await {
        Ok(session) => {
            // What the handshake learned: the pick, the pair, the expiry and
            // the time it last worked.
            let mut stored = credentials.clone();
            stored.tokens = session.tokens.clone();
            stored.expires_at = session.expires_at.or(stored.expires_at);
            stored.account_id = Some(session.account.ctid_trader_account_id);
            if stored.login.is_none() {
                stored.login = Some(session.account.trader_login.to_string());
            }
            let mut fields = stored.to_fields(Some(state.clock_now()));
            let broker_name = session.account.broker_title_short.trim();
            if !broker_name.is_empty() {
                fields.insert("broker".to_owned(), json!(broker_name));
            }
            store_fields(&state, Some(user_id), &account.id, fields).await?;
            TestResult {
                ok: true,
                error: None,
                accounts: Some(session.accounts),
            }
        }
        Err(error) => TestResult::failed(error.to_string()),
    };
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "account.test",
        &account.id,
        json!({ "platform": account.platform, "ok": result.ok }),
        if result.ok { "ok" } else { "failed" },
    )
    .await;
    Ok(Json(result))
}

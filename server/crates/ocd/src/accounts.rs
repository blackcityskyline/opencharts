//! Trading accounts (docs/ROADMAP.md → 39.2).
//!
//! An account is metadata plus a pointer to an encrypted credential. The
//! credential never leaves the server: no response carries it, its row id, or
//! the `secret_id` column. `POST /api/accounts/:id/test` builds the platform
//! adapter with the decrypted credential and reports only success or the
//! adapter's own message.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;

use oc_core::broker::{AccountingMode, PaperBroker};

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    broker::BrokerStore,
    now_seconds, AppState,
};

/// One audit row per change; a failed write must not undo the change the owner
/// asked for, so the error is logged and dropped.
async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    account: &str,
    detail: serde_json::Value,
    result: &str,
) {
    if let Err(error) = audit::record(
        &state.pool,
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

/// One row from `accounts`, including the pointer that never leaves the server.
pub struct StoredAccount {
    pub id: String,
    pub label: String,
    pub platform: String,
    pub mode: String,
    pub group_name: String,
    pub tags: Vec<String>,
    pub policy_note: String,
    pub secret_id: Option<String>,
    pub trading_enabled: bool,
    pub created_at: i64,
}

type Row = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    i64,
);

fn stored(row: Row) -> StoredAccount {
    let (
        id,
        label,
        platform,
        mode,
        group_name,
        tags,
        policy_note,
        secret_id,
        trading_enabled,
        created_at,
    ) = row;
    StoredAccount {
        id,
        label,
        platform,
        mode,
        group_name,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        policy_note,
        secret_id,
        trading_enabled: trading_enabled != 0,
        created_at,
    }
}

const COLUMNS: &str = "id, label, platform, mode, group_name, tags, policy_note, secret_id, \
                       trading_enabled, created_at";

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
    pub trading_enabled: bool,
    pub created_at: i64,
}

impl From<StoredAccount> for AccountView {
    fn from(account: StoredAccount) -> Self {
        AccountView {
            id: account.id,
            label: account.label,
            platform: account.platform,
            mode: account.mode,
            group_name: account.group_name,
            tags: account.tags,
            policy_note: account.policy_note,
            has_secret: account.secret_id.is_some(),
            trading_enabled: account.trading_enabled,
            created_at: account.created_at,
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
    /// Stored encrypted; omitted for an account with no credential yet.
    #[serde(default)]
    pub credential: Option<String>,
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
    /// Replaces the stored credential; the old secret row is deleted.
    #[serde(default)]
    pub credential: Option<String>,
    #[serde(default)]
    pub trading_enabled: Option<bool>,
    #[serde(default)]
    pub confirm_live: bool,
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

/// Live is the one mode that cannot be enabled by a stray boolean: the request
/// must say so explicitly (39.2).
fn live_guard(mode: &str, trading_enabled: bool, confirm_live: bool) -> Result<(), ApiError> {
    if mode == "live" && trading_enabled && !confirm_live {
        return Err(bad(
            "enabling trading on a live account requires `confirmLive: true`",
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

async fn fetch(pool: &SqlitePool, id: &str) -> Result<Option<StoredAccount>, ApiError> {
    let row: Option<Row> = sqlx::query_as(&format!("SELECT {COLUMNS} FROM accounts WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(row.map(stored))
}

async fn require(pool: &SqlitePool, id: &str) -> Result<StoredAccount, ApiError> {
    fetch(pool, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such account"))
}

pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<AccountView>>, ApiError> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM accounts ORDER BY created_at, id"
    ))
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|row| AccountView::from(stored(row)))
            .collect(),
    ))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<AccountView>, ApiError> {
    Ok(Json(AccountView::from(require(&state.pool, &id).await?)))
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

pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<AccountView>, ApiError> {
    validate(&body.label, &body.platform, &body.mode)?;
    let paper = body.platform.trim() == "paper";
    // A paper account is a trading account by definition; live still needs the
    // explicit acknowledgement.
    let trading_enabled = body.trading_enabled || paper;
    live_guard(&body.mode, trading_enabled, body.confirm_live)?;

    let secret_id = match body.credential.as_deref() {
        Some(credential) => {
            let store = state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
            Some(store.put(credential).await.map_err(ApiError::internal)?)
        }
        None => None,
    };

    let id = new_id();
    // Validate and build the broker before the account row exists, so a bad
    // starting balance or accounting mode leaves nothing behind.
    let broker = paper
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

    let tags = serde_json::to_string(&body.tags).expect("tags serialise");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         secret_id, trading_enabled, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(body.label.trim())
    .bind(body.platform.trim())
    .bind(&body.mode)
    .bind(&body.group_name)
    .bind(tags)
    .bind(&body.policy_note)
    .bind(&secret_id)
    .bind(i64::from(trading_enabled))
    .bind(now_seconds())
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
        json!({ "label": body.label, "platform": body.platform, "mode": body.mode }),
        "ok",
    )
    .await;
    Ok(Json(AccountView::from(require(&state.pool, &id).await?)))
}

pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<AccountView>, ApiError> {
    let current = require(&state.pool, &id).await?;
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
    let mode = body.mode.unwrap_or(current.mode);
    let trading_enabled = body.trading_enabled.unwrap_or(current.trading_enabled);
    validate(&label, &platform, &mode)?;
    live_guard(&mode, trading_enabled, body.confirm_live)?;

    let mut secret_id = current.secret_id.clone();
    let mut replaced = None;
    if let Some(credential) = body.credential.as_deref() {
        let store = state
            .secrets()
            .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
        let fresh = store.put(credential).await.map_err(ApiError::internal)?;
        replaced = secret_id.replace(fresh);
    }
    let tags = serde_json::to_string(&body.tags.unwrap_or(current.tags)).expect("tags serialise");

    sqlx::query(
        "UPDATE accounts SET label = ?, platform = ?, mode = ?, group_name = ?, tags = ?, \
         policy_note = ?, secret_id = ?, trading_enabled = ? WHERE id = ?",
    )
    .bind(label.trim())
    .bind(platform.trim())
    .bind(&mode)
    .bind(body.group_name.unwrap_or(current.group_name))
    .bind(tags)
    .bind(body.policy_note.unwrap_or(current.policy_note))
    .bind(&secret_id)
    .bind(i64::from(trading_enabled))
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // Only after the row points at the new secret: a crash between the two
    // leaves an orphan, never a dangling pointer.
    if let (Some(old), Some(store)) = (replaced, state.secrets()) {
        store.delete(&old).await.map_err(ApiError::internal)?;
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
        }),
        "ok",
    )
    .await;
    Ok(Json(AccountView::from(require(&state.pool, &id).await?)))
}

pub async fn remove(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let account = require(&state.pool, &id).await?;
    sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if let (Some(secret_id), Some(store)) = (account.secret_id, state.secrets()) {
        store.delete(&secret_id).await.map_err(ApiError::internal)?;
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
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct TestResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `POST /api/accounts/:id/test`: report reachability, never the credential.
pub async fn test(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<TestResult>, ApiError> {
    let account = require(&state.pool, &id).await?;
    let Some(secret_id) = account.secret_id.clone() else {
        return Err(bad("this account has no stored credential"));
    };
    let store = state
        .secrets()
        .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
    let credential = store
        .get(&secret_id)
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
    let result = TestResult {
        ok: outcome.is_ok(),
        error: outcome.err(),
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

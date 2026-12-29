//! The data-source registry (docs/ROADMAP.md → 50.4).
//!
//! One row per venue or account the terminal reads: what kind it is, what it is
//! called, whether it is enabled, and a pointer to its encrypted credential.
//! A kind declares its fields as data, so the settings form renders any kind —
//! including one added later — without new UI code.
//!
//! Two rules the tests pin:
//!
//! * no route, log line or audit row ever holds a field value. The credential
//!   is one JSON object in the secret store and only the feeds read it.
//! * the environment variables are imported **once**, into rows. After the
//!   marker row exists they are ignored, so editing them does nothing; the
//!   settings screen is the only way in.

use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::SqlitePool;

use crate::{
    audit,
    auth::{ApiError, AuthInfo},
    now_seconds,
    source::{SourceId, VenueSymbol},
    AppState,
};

/// One input of a kind. `secret` fields are masked in the UI and never
/// returned; `required` fields must be present when a row is created.
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub secret: bool,
    pub required: bool,
    pub help: &'static str,
    /// The vendor page where this value is created; empty for none.
    pub link: &'static str,
}

pub struct Kind {
    pub id: &'static str,
    pub label: &'static str,
    /// Empty for a public venue: nothing to enter, nothing to test.
    pub fields: &'static [Field],
    /// Environments the kind understands (`demo`/`live`, `practice`). Empty
    /// means the venue has no environment switch.
    pub environments: &'static [&'static str],
    pub help: &'static str,
}

const OANDA_FIELDS: &[Field] = &[
    Field {
        key: "token",
        label: "API token",
        secret: true,
        required: true,
        help: "A practice token: the terminal never trades this account.",
        link: "https://www.oanda.com/demo-account/tpa/personal_token",
    },
    Field {
        key: "account",
        label: "Account id",
        secret: false,
        required: true,
        help: "The `101-004-…` form shown in the account list.",
        link: "",
    },
];

const CTRADER_FIELDS: &[Field] = &[
    Field {
        key: "client_id",
        label: "Client id",
        secret: false,
        required: true,
        help: "From the application at openapi.ctrader.com.",
        link: "https://openapi.ctrader.com/apps",
    },
    Field {
        key: "client_secret",
        label: "Secret",
        secret: true,
        required: true,
        help: "Shown once when the application is created.",
        link: "",
    },
    Field {
        key: "access_token",
        label: "Access token",
        secret: true,
        required: true,
        help: "Leave empty when connecting with the button instead.",
        link: "",
    },
    Field {
        key: "refresh_token",
        label: "Refresh token",
        secret: true,
        required: false,
        help: "The server replaces this pair when the access token expires.",
        link: "",
    },
    Field {
        key: "login",
        label: "Trading account",
        secret: false,
        required: false,
        help: "The `traderLogin` to use; empty takes the first visible one.",
        link: "",
    },
];

pub const KINDS: &[Kind] = &[
    Kind {
        id: "oanda",
        label: "OANDA v20",
        fields: OANDA_FIELDS,
        environments: &["practice", "live"],
        help: "Practice account: REST candles and the price stream.",
    },
    Kind {
        id: "binance",
        label: "Binance",
        fields: &[],
        environments: &[],
        help: "Public market data: no key needed.",
    },
    Kind {
        id: "bybit",
        label: "Bybit",
        fields: &[],
        environments: &[],
        help: "Public market data: no key needed.",
    },
    Kind {
        id: "ctrader",
        label: "cTrader",
        fields: CTRADER_FIELDS,
        environments: &["demo", "live"],
        help: "Read-only quotes and candles from a cTrader Open API account.",
    },
];

/// A label as one symbol segment (50.8): lowercase, letters and digits kept,
/// every run of anything else becomes a single `-`. A free-text label such as
/// "Pepperstone demo / 1" has to fit in `ctrader.pepperstone-demo-1:EURUSD`.
pub fn slug(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut dash = false;
    for character in label.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// The prefix the symbols of one row carry (50.1, 50.8). The first row of a
/// kind is `ctrader:` — the name the roadmap, the smoke script and the owner's
/// templates already use — and every later row is `ctrader.<label>:` so two
/// accounts of one broker cannot collide.
pub fn namespace(rows: &[SourceRow], row: &SourceRow) -> String {
    let earlier = rows
        .iter()
        .take_while(|candidate| candidate.id != row.id)
        .any(|candidate| candidate.kind == row.kind);
    if earlier {
        format!("{}.{}:", row.kind, slug(&row.label))
    } else {
        format!("{}:", row.kind)
    }
}

pub fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.id == id)
}

/// Where the environment import looks for the old variables.
pub const ENV_MARKER: &str = "sources_imported";

/// One registry row as the server uses it (the credential id stays inside).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRow {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub environment: String,
    pub enabled: bool,
    pub secret_id: Option<String>,
    pub status: String,
    pub updated_at: i64,
    /// Terminal ids (`ctrader:EURUSD`); empty means the kind's defaults (50.9).
    pub symbols: Vec<String>,
    /// `None` takes the global default, `"direct"` no proxy, else a proxy id
    /// (66.2).
    pub proxy_id: Option<String>,
    /// The class of the last proxy failure (`connect`, `auth`, …), empty when
    /// the status is not `proxy_error` (66.4).
    pub status_detail: String,
    /// This row may go direct when its proxy fails. Off unless set (66.4).
    pub fallback_direct: bool,
    /// 69.3: whose row this is.
    pub user_id: Option<i64>,
}

const COLUMNS: &str = "id, kind, label, environment, enabled, secret_id, status, updated_at, \
     symbols, proxy_id, status_detail, fallback_direct, user_id";

/// The single current user (50.7).
///
/// One password means one owner today, so this is `owner` unless `OCD_OWNER`
/// says otherwise. Every source query filters by it all the same: adding real
/// users later is a login change, not a data migration. Read at call time, so
/// a test can point at another history without a restart.
async fn handler_user(state: &AppState, auth: Option<&AuthInfo>) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

pub fn owner() -> String {
    std::env::var("OCD_OWNER")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "owner".to_owned())
}

type Row = (
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    String,
    i64,
    String,
    Option<String>,
    String,
    i64,
    Option<i64>,
);

fn row(values: Row) -> SourceRow {
    let (
        id,
        kind,
        label,
        environment,
        enabled,
        secret_id,
        status,
        updated_at,
        symbols,
        proxy_id,
        status_detail,
        fallback_direct,
        user_id,
    ) = values;
    SourceRow {
        id,
        kind,
        label,
        environment,
        enabled: enabled != 0,
        secret_id,
        status,
        updated_at,
        symbols: serde_json::from_str(&symbols).unwrap_or_default(),
        proxy_id,
        status_detail,
        fallback_direct: fallback_direct != 0,
        user_id,
    }
}

/// Every row of one user, oldest first: the settings list, and the feed set (69.3).
pub async fn rows(pool: &SqlitePool, user_id: i64) -> Result<Vec<SourceRow>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM sources WHERE user_id = ? ORDER BY created_at, rowid"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(row).collect())
}

/// Only the enabled rows: what the feeds may use.
pub async fn enabled(pool: &SqlitePool, user_id: i64) -> Result<Vec<SourceRow>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM sources WHERE user_id = ? AND enabled = 1 \
         ORDER BY created_at, rowid"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(row).collect())
}

/// One row, by user: another user's id is simply not found.
pub async fn one(
    pool: &SqlitePool,
    user_id: i64,
    id: &str,
) -> Result<Option<SourceRow>, sqlx::Error> {
    let found: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM sources WHERE user_id = ? AND id = ?"
    ))
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(found.map(row))
}

/// Record what the feed found out about this row (`ok`, `auth failed`,
/// `unreachable`). A write only happens when the value changes: the refresh
/// loop calls this every pass and the row is not worth a write per pass.
pub async fn set_status(
    pool: &SqlitePool,
    user_id: i64,
    id: &str,
    status: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE sources SET status = ?, status_detail = '', updated_at = ? \
         WHERE user_id = ? AND id = ? AND (status <> ? OR status_detail <> '')",
    )
    .bind(status)
    .bind(now_seconds())
    .bind(user_id)
    .bind(id)
    .bind(status)
    .execute(pool)
    .await?;
    Ok(())
}

/// A dial that never reached the venue: `proxy_error` plus the class, so the
/// row says why it is down and never looks like a venue fault (66.4).
pub async fn report_proxy_failure(pool: &SqlitePool, user_id: i64, id: &str, class: &str) {
    if let Err(error) = sqlx::query(
        "UPDATE sources SET status = 'proxy_error', status_detail = ?, updated_at = ? \
         WHERE user_id = ? AND id = ? AND (status <> 'proxy_error' OR status_detail <> ?)",
    )
    .bind(class)
    .bind(now_seconds())
    .bind(user_id)
    .bind(id)
    .bind(class)
    .execute(pool)
    .await
    {
        tracing::warn!(%error, "the proxy status could not be written");
    }
}

/// [`set_status`] for a task that has no caller to return an error to.
pub async fn report_status(pool: &SqlitePool, user_id: i64, id: &str, status: &str) {
    if let Err(error) = set_status(pool, user_id, id, status).await {
        tracing::warn!(%error, "the source status could not be written");
    }
}

/// The decrypted field values of one row. `None` when the row has no secret or
/// the store is off; a broken secret is an error, never an empty map.
pub async fn credential(
    state: &AppState,
    row: &SourceRow,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(secret_id) = row.secret_id.as_deref() else {
        return Ok(None);
    };
    let store = state
        .secrets()
        .ok_or_else(|| "the secret store is not configured (OCD_MASTER_KEY_FILE)".to_owned())?;
    let text = store
        .get(row.user_id, secret_id)
        .await
        .map_err(|error| format!("the stored credential cannot be read: {error}"))?
        .ok_or_else(|| "the stored credential is gone".to_owned())?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| "the stored credential is not a field object".to_owned())?;
    Ok(Some(value.as_object().cloned().unwrap_or_default()))
}

/// A credential field as text, trimmed.
pub fn field<'a>(fields: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    fields.get(key).and_then(Value::as_str).map(str::trim)
}

/// Rewrite one row's encrypted credential (31.2). The whole field object is
/// replaced, so a refresh keeps the client id, secret and login the form wrote
/// and only swaps the pair. The old secret row is deleted; a failure to delete
/// is logged, not fatal — the fresh one is already in place.
pub(crate) async fn store_fields(
    state: &AppState,
    user_id: i64,
    id: &str,
    fields: Map<String, Value>,
) -> Result<(), String> {
    let store = state
        .secrets()
        .ok_or_else(|| "the secret store is not configured (OCD_MASTER_KEY_FILE)".to_owned())?;
    let current = one(&state.pool, user_id, id)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "the source row is gone".to_owned())?;
    let fresh = store
        .put(Some(user_id), &Value::Object(fields).to_string())
        .await
        .map_err(|error| error.to_string())?;
    sqlx::query("UPDATE sources SET secret_id = ?, updated_at = ? WHERE user_id = ? AND id = ?")
        .bind(&fresh)
        .bind(now_seconds())
        .bind(user_id)
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(old) = current.secret_id {
        if let Err(error) = store.delete(Some(user_id), &old).await {
            tracing::warn!(%error, "the replaced source secret could not be deleted");
        }
    }
    Ok(())
}

/// The refresh callback of one row: the new pair is written into the row's
/// secret **before** the caller uses it, because the old pair is already dead
/// on the server (docs/CTRADER.md → token refresh).
pub fn token_saver(state: AppState, user_id: i64, id: String) -> crate::ctrader::SaveTokens {
    std::sync::Arc::new(move |tokens, expires_at| {
        let state = state.clone();
        let id = id.clone();
        Box::pin(async move {
            let current = one(&state.pool, user_id, &id)
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "the source row is gone".to_owned())?;
            let mut fields = credential(&state, &current)
                .await?
                .ok_or_else(|| "the source has no credential to update".to_owned())?;
            fields.insert("access_token".to_owned(), json!(tokens.access_token));
            fields.insert("refresh_token".to_owned(), json!(tokens.refresh_token));
            if let Some(expires_at) = expires_at {
                fields.insert("expires_at".to_owned(), json!(expires_at));
            }
            store_fields(&state, user_id, &id, fields).await
        })
    })
}

/// The wire shape: no `secret_id`, only whether one exists.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub environment: String,
    pub enabled: bool,
    pub status: String,
    pub has_secret: bool,
    pub updated_at: i64,
    /// Empty means the kind's defaults (50.9); otherwise the row's own set.
    pub symbols: Vec<String>,
    /// The proxy this row leaves through (66.2): `null` is the global default.
    pub proxy_id: Option<String>,
    /// Server seconds of the newest tick on this row's namespace (53.5);
    /// `None` means none since the process started.
    pub last_tick: Option<i64>,
    /// The class of the last proxy failure when `status` is `proxy_error`
    /// (66.4); empty otherwise.
    pub status_detail: String,
    /// This row may go direct when its proxy fails (66.4). Off by default.
    pub fallback_direct: bool,
    /// How the row leaves, in words for the Sources page (66.4).
    pub proxy_name: String,
    /// The profile it actually uses; `None` for a direct route.
    pub proxy_used: Option<String>,
}

impl From<SourceRow> for SourceView {
    fn from(row: SourceRow) -> Self {
        SourceView {
            id: row.id,
            kind: row.kind,
            label: row.label,
            environment: row.environment,
            enabled: row.enabled,
            status: row.status,
            has_secret: row.secret_id.is_some(),
            updated_at: row.updated_at,
            symbols: row.symbols,
            proxy_id: row.proxy_id,
            last_tick: None,
            status_detail: row.status_detail,
            fallback_direct: row.fallback_direct,
            proxy_name: String::new(),
            proxy_used: None,
        }
    }
}

/// One row as the Sources page reads it: the stored fields plus what only the
/// running process knows (last tick, the route it resolves to).
pub async fn view(state: &AppState, row: SourceRow) -> SourceView {
    let labels = crate::net::labels(state).await;
    view_with(state, row, &labels)
}

/// The same with the proxy names already read (a list pass reads them once).
pub fn view_with(state: &AppState, row: SourceRow, labels: &crate::net::Labels) -> SourceView {
    let mut view = SourceView::from(row);
    view.last_tick = state.last_tick(&view.id);
    (view.proxy_name, view.proxy_used) = crate::net::describe(labels, view.proxy_id.as_deref());
    view
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindView {
    pub id: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub environments: &'static [&'static str],
    pub fields: Vec<FieldView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldView {
    pub key: &'static str,
    pub label: &'static str,
    pub secret: bool,
    pub required: bool,
    pub help: &'static str,
    pub link: &'static str,
}

/// The declarations, for the generic form (50.6): one entry per kind.
pub fn catalog() -> Vec<KindView> {
    KINDS
        .iter()
        .map(|kind| KindView {
            id: kind.id,
            label: kind.label,
            help: kind.help,
            environments: kind.environments,
            fields: kind
                .fields
                .iter()
                .map(|field| FieldView {
                    key: field.key,
                    label: field.label,
                    secret: field.secret,
                    required: field.required,
                    help: field.help,
                    link: field.link,
                })
                .collect(),
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// The kind's fields, by `Field::key`.
    #[serde(default)]
    pub fields: Option<Map<String, Value>>,
    /// Terminal ids; empty means the kind's defaults (50.9).
    #[serde(default)]
    pub symbols: Option<Vec<String>>,
    /// `null`/omitted takes the global default, `"direct"` no proxy, else a
    /// proxy id (66.2).
    #[serde(default)]
    pub proxy_id: Option<String>,
    /// May this row go direct when its proxy fails (66.4)? Off by default.
    #[serde(default)]
    pub fallback_direct: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Replaces every field: a form always sends the whole object.
    #[serde(default)]
    pub fields: Option<Map<String, Value>>,
    /// Replaces the whole list (50.9). Omitted leaves it alone; `[]` puts the
    /// kind's defaults back.
    #[serde(default)]
    pub symbols: Option<Vec<String>>,
    /// Omitted leaves the route alone; `""` puts the global default back;
    /// `"direct"` or a proxy id selects one (66.2).
    #[serde(default)]
    pub proxy_id: Option<String>,
    /// Omitted keeps the setting; a trading account's switch needs the PIN
    /// (66.4/66.5), which the accounts endpoint owns.
    #[serde(default)]
    pub fallback_direct: Option<bool>,
    /// 73.18: replacing the shared credential under a routed linked account
    /// needs the PIN, like an account credential swap.
    #[serde(default)]
    pub pin: Option<String>,
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// A row's route (66.2): `direct`, nothing, or a profile that exists. A typo
/// is refused here, so a feed never starts on a route that cannot work.
pub(crate) async fn check_proxy(
    state: &AppState,
    user_id: i64,
    value: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let Some(choice) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if choice.eq_ignore_ascii_case(crate::net::DIRECT) {
        return Ok(Some(crate::net::DIRECT.to_owned()));
    }
    let found = crate::proxies::one(&state.pool, user_id, choice)
        .await
        .map_err(ApiError::internal)?;
    match found {
        Some(_) => Ok(Some(choice.to_owned())),
        None => Err(bad(format!("`proxyId` names no proxy: {choice:?}"))),
    }
}

fn new_id() -> String {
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
    format!("src-{nanos}-{}", std::process::id())
}

/// The feed ids one kind can serve: a single row may cover two markets
/// (`binance` is spot and perp), and its symbol list may name either.
fn source_ids(kind: &str) -> &'static [SourceId] {
    match kind {
        "oanda" => &[SourceId::Oanda],
        "binance" => &[SourceId::BinanceSpot, SourceId::BinancePerp],
        "bybit" => &[SourceId::BybitSpot, SourceId::BybitLinear],
        "ctrader" => &[SourceId::Ctrader],
        _ => &[],
    }
}

/// Every terminal id the kind's venues have listed, or `None` until at least
/// one list has landed: a save before the first fetch must not be refused for
/// lack of a list the server has not seen yet.
fn known_symbols(state: &AppState, kind: &str) -> Option<Vec<String>> {
    let sources = source_ids(kind);
    if sources.is_empty() {
        return Some(Vec::new());
    }
    let mut known = Vec::new();
    let mut any = false;
    for source in sources {
        if let Some(list) = state.interest().cached_instruments(*source) {
            any = true;
            for instrument in list {
                known.push(match *source {
                    SourceId::Oanda => crate::oanda::from_instrument(&instrument.name),
                    other => VenueSymbol {
                        source: other,
                        symbol: instrument.name.clone(),
                    }
                    .format(),
                });
            }
        }
    }
    any.then_some(known)
}

/// Levenshtein distance, two rows: only used to suggest names for a typo.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (row, left) in a.chars().enumerate() {
        let mut current = vec![row + 1];
        for (column, right) in b.iter().enumerate() {
            let replace = previous[column] + usize::from(left != *right);
            current.push(
                replace
                    .min(previous[column + 1] + 1)
                    .min(current[column] + 1),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

fn nearest(wanted: &str, known: &[String]) -> Vec<String> {
    let mut scored: Vec<(usize, String)> = known
        .iter()
        .map(|candidate| {
            (
                distance(
                    &wanted.to_ascii_uppercase(),
                    &candidate.to_ascii_uppercase(),
                ),
                candidate.clone(),
            )
        })
        .collect();
    scored.sort();
    scored.dedup_by(|left, right| left.1 == right.1);
    scored.into_iter().take(3).map(|(_, name)| name).collect()
}

/// Normalize and check a row's symbol list (50.9). `None` and an empty list
/// are both "the kind's defaults". A name the venue lists is stored in its
/// canonical form; a typo is refused with the nearest names, and an id from
/// another venue is refused with the venue's prefix.
fn check_symbols(
    state: &AppState,
    kind: &Kind,
    symbols: Option<&[String]>,
) -> Result<Vec<String>, ApiError> {
    let Some(entries) = symbols else {
        return Ok(Vec::new());
    };
    // A settings list is hand-written; a 2 MB body of symbols would only pay
    // the nearest-name search. Cap before the loop, not inside it.
    if entries.len() > 200 {
        return Err(bad(format!(
            "a symbol list holds at most 200 names, not {}",
            entries.len()
        )));
    }
    let allowed = source_ids(kind.id);
    let known = known_symbols(state, kind.id);
    let mut cleaned: Vec<String> = Vec::new();
    for entry in entries {
        let text = entry.trim();
        if text.is_empty() {
            continue;
        }
        if text.len() > 40 {
            return Err(bad(format!("{text:?} is too long to be a symbol")));
        }
        let parsed = VenueSymbol::parse(text)
            .map_err(|error| bad(format!("{text:?} is not a symbol: {error}")))?;
        if !allowed.contains(&parsed.source) {
            return Err(bad(format!(
                "{text:?} is not a symbol of {}; use {}",
                kind.id,
                allowed
                    .iter()
                    .map(|source| format!("{}:SYMBOL", source.venue()))
                    .collect::<Vec<_>>()
                    .join(" or ")
            )));
        }
        let id = parsed.format();
        if let Some(known) = &known {
            if !known
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&id))
            {
                let close = nearest(&id, known);
                return Err(bad(format!(
                    "{id} is not listed by {}; nearest: {}",
                    kind.id,
                    close.join(", ")
                )));
            }
        }
        if !cleaned.iter().any(|seen| seen.eq_ignore_ascii_case(&id)) {
            cleaned.push(id);
        }
    }
    Ok(cleaned)
}

/// The field object a row may store: known keys only, no empty values, every
/// required key present. An unknown key is refused by name so the form and the
/// declaration cannot drift.
fn check_fields(
    kind: &Kind,
    fields: Option<&Map<String, Value>>,
) -> Result<Map<String, Value>, ApiError> {
    let mut cleaned = Map::new();
    for (key, value) in fields.into_iter().flatten() {
        if !kind.fields.iter().any(|field| field.key == key) {
            return Err(bad(format!(
                "{:?} is not a field of {}, use one of {}",
                key,
                kind.id,
                kind.fields
                    .iter()
                    .map(|field| field.key)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let text = value.as_str().map(str::trim).unwrap_or_default();
        if !text.is_empty() {
            cleaned.insert(key.clone(), Value::String(text.to_owned()));
        }
    }
    for field in kind.fields.iter().filter(|field| field.required) {
        if !cleaned.contains_key(field.key) {
            return Err(bad(format!(
                "{} needs its {:?} field",
                kind.id, field.label
            )));
        }
    }
    Ok(cleaned)
}

fn check_environment(kind: &Kind, value: &str) -> Result<String, ApiError> {
    let value = value.trim();
    if kind.environments.is_empty() {
        return Ok(String::new());
    }
    if value.is_empty() {
        return Ok(kind.environments[0].to_owned());
    }
    if !kind.environments.contains(&value) {
        return Err(bad(format!(
            "{:?} is not an environment of {}, use one of {}",
            value,
            kind.id,
            kind.environments.join(", ")
        )));
    }
    Ok(value.to_owned())
}

async fn log(
    state: &AppState,
    auth: Option<&AuthInfo>,
    action: &str,
    id: &str,
    detail: Value,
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

/// `GET /api/sources`: the rows, never a field value.
pub async fn list(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Vec<SourceView>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows = rows(&state.pool, user_id)
        .await
        .map_err(ApiError::internal)?;
    // One read of the defaults and the profile names for the whole page.
    let labels = crate::net::labels(&state).await;
    let views: Vec<SourceView> = rows
        .into_iter()
        .map(|row| view_with(&state, row, &labels))
        .collect();
    Ok(Json(views))
}

/// `GET /api/sources/kinds`: the declarations the generic form renders.
pub async fn kinds() -> Json<Vec<KindView>> {
    Json(catalog())
}

pub async fn create(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<SourceView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let kind =
        kind(body.kind.trim()).ok_or_else(|| bad(format!("unknown kind {:?}", body.kind)))?;
    let label = body.label.trim();
    if label.is_empty() {
        return Err(bad("`label` is required"));
    }
    let environment = check_environment(kind, &body.environment)?;
    let fields = check_fields(kind, body.fields.as_ref())?;
    let symbols = check_symbols(&state, kind, body.symbols.as_deref())?;
    let proxy_id = check_proxy(&state, user_id, body.proxy_id.as_deref()).await?;
    let secret_id = match fields.is_empty() {
        true => None,
        false => {
            let store = state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
            Some(
                store
                    .put(Some(user_id), &Value::Object(fields).to_string())
                    .await
                    .map_err(ApiError::internal)?,
            )
        }
    };

    let id = new_id();
    let now = now_seconds();
    // Both keys land together (69.3): `owner` TEXT is a leftover that nothing
    // reads; the user id is the key, and the unique label is per user.
    let owner_name = crate::users::name_of(&state.pool, user_id)
        .await
        .map_err(ApiError::internal)?
        .unwrap_or_else(owner);
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, proxy_id, fallback_direct, created_at, updated_at, user_id) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'new', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(owner_name)
    .bind(kind.id)
    .bind(label)
    .bind(&environment)
    .bind(i64::from(body.enabled.unwrap_or(true)))
    .bind(&secret_id)
    .bind(serde_json::to_string(&symbols).unwrap_or_else(|_| "[]".to_owned()))
    .bind(&proxy_id)
    .bind(i64::from(body.fallback_direct))
    .bind(now)
    .bind(now)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .map_err(|error| match error {
        sqlx::Error::Database(ref failure) if failure.is_unique_violation() => bad(format!(
            "there is already a {} source labelled {label:?}",
            kind.id
        )),
        other => ApiError::internal(other),
    })?;

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "source.create",
        &id,
        json!({ "kind": kind.id, "label": label, "environment": environment }),
        "ok",
    )
    .await;
    let created = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the source row vanished"))?;
    Ok(Json(view(&state, created).await))
}

pub async fn patch(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<PatchBody>,
) -> Result<Json<SourceView>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let user_id = handler_user(&state, auth_ref).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such source"))?;
    let kind = kind(&current.kind)
        .ok_or_else(|| ApiError::internal(format!("stored kind {:?} is gone", current.kind)))?;
    let label = body.label.unwrap_or(current.label);
    let label = label.trim();
    if label.is_empty() {
        return Err(bad("`label` is required"));
    }
    let environment = check_environment(
        kind,
        body.environment.as_deref().unwrap_or(&current.environment),
    )?;
    let requested = body
        .symbols
        .as_deref()
        .unwrap_or(current.symbols.as_slice());
    let symbols = check_symbols(&state, kind, Some(requested))?;
    let proxy_id = match body.proxy_id.as_deref() {
        None => current.proxy_id.clone(),
        Some("") => None,
        Some(choice) => check_proxy(&state, user_id, Some(choice)).await?,
    };
    let fallback_direct = body.fallback_direct.unwrap_or(current.fallback_direct);
    // 73.18: a linked trading account takes its environment from its mode, so
    // changing the source under it to another environment would break it.
    if environment != current.environment {
        let linked: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT mode FROM accounts WHERE user_id = ? AND credential_source = ?",
        )
        .bind(user_id)
        .bind(&id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if let Some(mode) = linked.iter().find(|mode| mode.as_str() != environment) {
            return Err(bad(format!(
                "the data source environment must match its linked account mode ({mode})"
            )));
        }
    }

    let linked_accounts: Vec<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT id, proxy_id, fallback_direct FROM accounts \
         WHERE user_id = ? AND credential_source = ?",
    )
    .bind(user_id)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let mut secret_id = current.secret_id.clone();
    let mut replaced = None;
    if let Some(fields) = body.fields.as_ref() {
        let cleaned = check_fields(kind, Some(fields))?;
        if cleaned.is_empty() {
            if !linked_accounts.is_empty() {
                return Err(bad(
                    "the data source credential is in use by a linked account",
                ));
            }
            replaced = secret_id.take();
        } else {
            if linked_accounts
                .iter()
                .any(|(_, proxy, fallback)| proxy.is_some() || *fallback != 0)
            {
                crate::proxies::session_only(auth_ref)?;
                let Some(pin) = body.pin.clone() else {
                    return Err(ApiError::new(
                        StatusCode::FORBIDDEN,
                        "pin_required",
                        "replacing the credential under a linked account with a route needs the PIN",
                    ));
                };
                let ip = crate::auth::request_ip(addr.ip(), &headers, &state.trusted_proxies);
                let pin_owner = crate::auth::acting_user(&state, auth_ref).await?;
                crate::trading::check_pin(&state, ip, pin_owner, pin).await?;
            }
            let store = state
                .secrets()
                .ok_or_else(|| bad("the secret store is not configured (OCD_MASTER_KEY_FILE)"))?;
            let fresh = store
                .put(Some(user_id), &Value::Object(cleaned).to_string())
                .await
                .map_err(ApiError::internal)?;
            replaced = secret_id.replace(fresh);
        }
    }

    sqlx::query(
        "UPDATE sources SET label = ?, environment = ?, enabled = ?, secret_id = ?, \
         symbols = ?, proxy_id = ?, fallback_direct = ?, updated_at = ? \
         WHERE user_id = ? AND id = ?",
    )
    .bind(label)
    .bind(&environment)
    .bind(i64::from(body.enabled.unwrap_or(current.enabled)))
    .bind(&secret_id)
    .bind(serde_json::to_string(&symbols).unwrap_or_else(|_| "[]".to_owned()))
    .bind(&proxy_id)
    .bind(i64::from(fallback_direct))
    .bind(now_seconds())
    .bind(user_id)
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(|error| match error {
        sqlx::Error::Database(ref failure) if failure.is_unique_violation() => bad(format!(
            "there is already a {} source labelled {label:?}",
            kind.id
        )),
        other => ApiError::internal(other),
    })?;

    // A replaced credential invalidates every linked account's cached adapter.
    if body.fields.is_some() {
        for (account_id, _, _) in &linked_accounts {
            state.broker_adapters().forget(account_id);
        }
    }

    // After the row points at the new secret: a crash between the two leaves
    // an orphan, never a dangling pointer.
    if let (Some(old), Some(store)) = (replaced, state.secrets()) {
        store
            .delete(Some(user_id), &old)
            .await
            .map_err(ApiError::internal)?;
    }

    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "source.update",
        &id,
        json!({
            "kind": kind.id,
            "label": label,
            "environment": environment,
            "enabled": body.enabled.unwrap_or(current.enabled),
            "fieldsReplaced": body.fields.is_some(),
            "fallbackDirect": fallback_direct,
        }),
        "ok",
    )
    .await;
    let updated = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::internal("the source row vanished"))?;
    Ok(Json(view(&state, updated).await))
}

pub async fn remove(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such source"))?;
    let linked: Option<String> = sqlx::query_scalar(
        "SELECT label FROM accounts WHERE user_id = ? AND credential_source = ? \
         ORDER BY created_at LIMIT 1",
    )
    .bind(user_id)
    .bind(&id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if let Some(label) = linked {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "source_linked",
            format!("the data source is used by account {label:?}"),
        ));
    }
    sqlx::query("DELETE FROM sources WHERE user_id = ? AND id = ?")
        .bind(user_id)
        .bind(&id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if let (Some(secret_id), Some(store)) = (current.secret_id.clone(), state.secrets()) {
        store
            .delete(Some(user_id), &secret_id)
            .await
            .map_err(ApiError::internal)?;
    }
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "source.delete",
        &id,
        json!({ "kind": current.kind, "label": current.label }),
        "ok",
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct Probe {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What the row's `status` becomes; never part of the response.
    #[serde(skip)]
    pub status: &'static str,
}

impl Probe {
    fn passed(detail: String) -> Self {
        Self {
            ok: true,
            detail: Some(detail),
            error: None,
            status: "ok",
        }
    }

    fn failed(error: String) -> Self {
        Self {
            ok: false,
            detail: None,
            error: Some(error),
            status: "failed",
        }
    }

    /// The refresh token is dead: the status says what the owner must do, and
    /// the feed of 31.4 stops on it instead of reconnecting.
    fn reauthorize(error: String) -> Self {
        Self {
            ok: false,
            detail: None,
            error: Some(error),
            status: crate::ctrader::REAUTHORIZE_STATUS,
        }
    }
}

/// The status a failure the owner alone can fix puts on the row, or `None` for
/// a failure a reconnect may cure. Read by the probe, the supervisor and the
/// instrument refresh from the one wording in `ctrader::REAUTHORIZE_STATUS`.
pub fn fatal_status(message: &str) -> Option<&'static str> {
    message
        .contains("re-authorize")
        .then_some(crate::ctrader::REAUTHORIZE_STATUS)
}

/// A keyed kind answers its own reachability question; a public venue has
/// nothing to test, so it says so instead of faking a call. The answer never
/// repeats a field value — only the venue's own words.
pub async fn probe(state: &AppState, row: &SourceRow, fields: &Map<String, Value>) -> Probe {
    let kind = row.kind.as_str();
    match kind {
        "binance" | "bybit" => Probe::passed("public market data: no key to test".to_owned()),
        "oanda" => {
            let credentials = crate::oanda::Credentials::new(
                field(fields, "token").unwrap_or_default(),
                field(fields, "account").unwrap_or_default(),
                crate::oanda::OandaEnv::Practice,
            );
            let client = crate::oanda::OandaClient::new(
                credentials.token(),
                credentials.account(),
                credentials.env(),
            )
            .with_route(crate::net::route(state, Some(&row.id)).await);
            let source = crate::source::OandaSource::new(client);
            match crate::source::MarketSource::instruments(&source).await {
                Ok(list) => Probe::passed(format!("{} instruments", list.len())),
                Err(error) => Probe::failed(error),
            }
        }
        "ctrader" => crate::sources::ctrader_probe(state, row, fields).await,
        other => Probe::failed(format!("{other} has no connection test yet")),
    }
}

/// The cTrader handshake (31.2) behind the Test button: app auth, the account
/// list, the pick and the account auth. A refreshed pair is written into the
/// row's secret before it is used, exactly like the account test of 50.1.
async fn ctrader_probe(state: &AppState, row: &SourceRow, fields: &Map<String, Value>) -> Probe {
    let mut fields = fields.clone();
    // The registry keeps the environment in the row; the credential object
    // carries it among its fields.
    fields.insert("environment".to_owned(), json!(row.environment));
    let credentials = match crate::ctrader::Credentials::from_fields(&fields) {
        Ok(credentials) => credentials,
        Err(error) => return Probe::failed(error),
    };
    let Some(user_id) = row.user_id else {
        return Probe::failed("the source has no owner".to_owned());
    };
    let url = state.ctrader_url(credentials.environment);
    let save = token_saver(state.clone(), user_id, row.id.clone());
    let route = crate::net::route(state, Some(&row.id)).await;
    match crate::ctrader::authorize(&url, &credentials, Some(save), &route).await {
        Ok(session) => Probe::passed(format!(
            "{} accounts, using {}",
            session.accounts.len(),
            session.account.trader_login
        )),
        Err(error) if error.is_reauthorize() => Probe::reauthorize(error.to_string()),
        Err(error) => Probe::failed(error.to_string()),
    }
}

/// `POST /api/sources/:id/test`.
pub async fn test(
    State(state): State<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Probe>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let current = one(&state.pool, user_id, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such source"))?;
    let kind = kind(&current.kind)
        .ok_or_else(|| ApiError::internal(format!("stored kind {:?} is gone", current.kind)))?;
    let fields = credential(&state, &current)
        .await
        .map_err(bad)?
        .unwrap_or_default();
    let result = probe(&state, &current, &fields).await;
    sqlx::query(
        "UPDATE sources SET status = ?, status_detail = '', updated_at = ? \
         WHERE user_id = ? AND id = ?",
    )
    .bind(result.status)
    .bind(now_seconds())
    .bind(user_id)
    .bind(&id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    log(
        &state,
        auth.as_ref().map(|Extension(info)| info),
        "source.test",
        &id,
        json!({ "kind": kind.id, "ok": result.ok }),
        if result.ok { "ok" } else { "failed" },
    )
    .await;
    Ok(Json(result))
}

/// Import the old environment variables into rows, once (50.4).
///
/// Every value is a secret and only the encrypted store may hold one, so with
/// the store off nothing is imported and the marker is not written: the
/// environment keeps working until a master key exists.
/// One row the environment seeds: kind, label, environment, fields, symbols.
type ImportedRow = (
    &'static str,
    String,
    String,
    Map<String, Value>,
    Vec<String>,
);

pub async fn import_env(
    state: &AppState,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<usize, ApiError> {
    let marker: Option<(String,)> = sqlx::query_as("SELECT value FROM meta WHERE key = ?")
        .bind(ENV_MARKER)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if marker.is_some() {
        return Ok(0);
    }

    let get = |key: &str| {
        lookup(key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let mut wanted: Vec<ImportedRow> = Vec::new();
    let mut oanda = Map::new();
    if let Some(token) = get("OANDA_TOKEN") {
        oanda.insert("token".to_owned(), Value::String(token));
    }
    if let Some(account) = get("OANDA_ACCOUNT_ID") {
        oanda.insert("account".to_owned(), Value::String(account));
    }
    if !oanda.is_empty() {
        wanted.push((
            "oanda",
            "OANDA".to_owned(),
            get("OANDA_ENV").unwrap_or_else(|| "practice".to_owned()),
            oanda,
            Vec::new(),
        ));
    }
    let mut ctrader = Map::new();
    for (env, field) in [
        ("OCD_CTRADER_CLIENT_ID", "client_id"),
        ("OCD_CTRADER_SECRET", "client_secret"),
        ("OCD_CTRADER_ACCESS_TOKEN", "access_token"),
        ("OCD_CTRADER_REFRESH_TOKEN", "refresh_token"),
        ("OCD_CTRADER_ACCOUNT_LOGIN", "login"),
    ] {
        if let Some(value) = get(env) {
            ctrader.insert(field.to_owned(), Value::String(value));
        }
    }
    if !ctrader.is_empty() {
        // 50.9: the variable is the first-run seed of the row's symbol list;
        // after the import the settings screen owns it, like every other key.
        let symbols = get("OCD_CTRADER_SYMBOLS")
            .map(|list| {
                list.split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(|name| {
                        VenueSymbol {
                            source: SourceId::Ctrader,
                            symbol: name.to_owned(),
                        }
                        .format()
                    })
                    .collect()
            })
            .unwrap_or_default();
        wanted.push((
            "ctrader",
            "cTrader".to_owned(),
            get("OCD_CTRADER_ENV").unwrap_or_else(|| "demo".to_owned()),
            ctrader,
            symbols,
        ));
    }
    // Public venues have no variables but are rows all the same, so the screen
    // lists them and the feeds read their enabled flag.
    for (id, label) in [("binance", "Binance"), ("bybit", "Bybit")] {
        wanted.push((id, label.to_owned(), String::new(), Map::new(), Vec::new()));
    }

    let needs_store = wanted.iter().any(|(_, _, _, fields, _)| !fields.is_empty());
    if needs_store && state.secrets().is_none() {
        tracing::warn!(
            "OCD_MASTER_KEY_FILE is not set: the environment variables are still the source of \
             keys and were not imported"
        );
        return Ok(0);
    }

    // The import writes the owner's rows (69.3). No owner means no import:
    // the label is unique per user, and NULL rows are not deduplicated by the
    // index, so a missing id would add a duplicate row on every start.
    let owner_id = match crate::users::resolve_owner_id(&state.pool).await {
        Some(id) => id,
        // No owner row yet (a bare test, or a start that has not bound him):
        // make him the way startup does, so the rows are never unowned.
        None => crate::users::ensure_owner(&state.pool, &crate::sources::owner())
            .await
            .map_err(ApiError::internal)?,
    };
    let mut imported = 0;
    for (kind_id, label, environment, fields, symbols) in wanted {
        let kind = kind(kind_id).expect("declared kind");
        let environment = check_environment(kind, &environment).map_err(|error| {
            let (_, message, _) = error.parts();
            ApiError::internal(format!("a stored source cannot be imported: {message}"))
        })?;
        let secret_id = match fields.is_empty() {
            true => None,
            false => {
                let store = state.secrets().expect("checked above");
                Some(
                    store
                        .put(Some(owner_id), &Value::Object(fields).to_string())
                        .await
                        .map_err(ApiError::internal)?,
                )
            }
        };
        let now = now_seconds();
        let written = sqlx::query(
            "INSERT OR IGNORE INTO sources (id, owner, kind, label, environment, enabled, \
             secret_id, status, symbols, created_at, updated_at, user_id) \
             VALUES (?, ?, ?, ?, ?, 1, ?, 'imported', ?, ?, ?, ?)",
        )
        .bind(new_id())
        .bind(owner())
        .bind(kind_id)
        .bind(&label)
        .bind(&environment)
        .bind(&secret_id)
        .bind(serde_json::to_string(&symbols).unwrap_or_else(|_| "[]".to_owned()))
        .bind(now)
        .bind(now)
        .bind(owner_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        imported += written.rows_affected() as usize;
    }

    sqlx::query("INSERT INTO meta (key, value) VALUES (?, ?)")
        .bind(ENV_MARKER)
        .bind("done")
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if imported > 0 {
        tracing::info!(
            rows = imported,
            "imported the environment variables into source rows; the variables are ignored from \
             now on, edit the sources instead"
        );
    }
    Ok(imported)
}

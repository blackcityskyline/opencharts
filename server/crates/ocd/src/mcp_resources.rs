//! MCP resources and subscriptions (docs/ROADMAP.md → 51.2).
//!
//! The addressable read-only objects an agent can open: a trade, its
//! screenshots, an account and its equity record, a lab account's report, the
//! calendar for today, the owner's strategy rules, the sessions and one
//! symbol. Each URI is rendered by the handler that already answers the same
//! question over HTTP, so the rules (ownership, not-found, shape) are shared,
//! and each read is capped like a tool result.
//!
//! Subscriptions are per token and in memory. A change publishes one event;
//! the `GET /mcp` stream forwards it only to a token that subscribed to that
//! URI, so a client sees exactly one update per change. Creating or deleting an
//! object also publishes `list_changed`, because `resources/list` enumerates
//! the recent ones.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    sync::Mutex,
};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures_util::stream;
use serde_json::{json, Value};
use sqlx::Row;
use tokio::sync::broadcast;

use crate::{
    accounts,
    api_tokens::{self, TokenRow},
    auth::ApiError,
    calendar, journal_api, kv, lab_api, market, mcp, now_seconds, AppState,
};

/// The owner's rules, in his words: markdown, stored as one kv row.
pub const STRATEGY_KEY: &str = "oc_strategy_rules";
pub const STRATEGY_URI: &str = "ocd://strategy/rules";
pub const SESSIONS_URI: &str = "ocd://sessions";
pub const CALENDAR_TODAY_URI: &str = "ocd://calendar/today";
pub const ALERTS_URI: &str = "ocd://alerts";
pub const HISTORY_COVERAGE_URI: &str = "ocd://history/coverage";
pub const HISTORY_COVERAGE_PREFIX: &str = "ocd://history/coverage/";
pub(crate) use oc_core::mcp_resources::valid_id;
/// The indicator plugin contract, loaded by the `build_indicator` prompt (51.3).
pub use oc_core::mcp_resources::DOC_INDICATOR_URI;

const INDICATOR_SDK: &str = r##"# Indicator plugin contract

An indicator is data plus one pure function. A plugin lives in
`src/lib/indicator-plugins/` and is appended to `INDICATOR_PLUGINS` in
`registry.ts`.

```ts
const MY_INDICATOR = {
  id: "MY_INDICATOR",          // persisted in chart templates — never rename
  label: "My Indicator",
  pane: "overlay",             // "overlay" shares the price pane, "below" gets its own
  color: "#2196f3",
  params: [
    { key: "length", label: "Length", kind: "number", default: 20, min: 1, max: 500 },
  ],
  compute(candles, params, ctx) {
    return {
      series: [{ key: "line", kind: "line", points, scale: "right", color: "#2196f3" }],
      // optional: levels (horizontal lines), markers (arrows on bars)
    };
  },
};
```

- `compute` is pure and runs on every candle change: linear, no I/O, no state,
  no caching. Params arrive as numbers (`1`/`0` for booleans).
- `params` is the settings contract; `defaultParams` is derived from it. A
  `number`/`boolean` default is a **number** (booleans are `1`/`0`), and a
  `select` needs `options: [{ value: 1, label: "..." }]`; `key`, `label`, `kind`
  and `default` are required.
- Points carry `time` in **seconds**, oldest first, and only for bars with a
  value (no `NaN` padding).
- `overlay` series use `scale: "right"`; a `below` plugin gets its own pane and
  all its series share one `scale` id.
- One instance per placed indicator (id + params); instances persist in
  `localStorage["oc_indicators"]` and templates store `indicatorSet`.
- Boxes, tables and segments need a chart primitive, not a series: see
  `src/lib/chart-plugins/bands-indicator/` for the `ISeriesPrimitive` pattern.
"##;

const TRADE_PREFIX: &str = "ocd://journal/trade/";
const ACCOUNT_PREFIX: &str = "ocd://account/";
const LAB_PREFIX: &str = "ocd://lab/";
const SYMBOL_PREFIX: &str = "ocd://symbols/";

pub fn trade_uri(id: &str) -> String {
    format!("{TRADE_PREFIX}{id}")
}

pub fn screenshots_uri(id: &str) -> String {
    format!("{TRADE_PREFIX}{id}/screenshots")
}

pub fn account_uri(id: &str) -> String {
    format!("{ACCOUNT_PREFIX}{id}")
}

pub fn equity_uri(id: &str) -> String {
    format!("{ACCOUNT_PREFIX}{id}/equity")
}

pub fn lab_report_uri(id: &str) -> String {
    format!("{LAB_PREFIX}{id}/report")
}

/// One change on the resource bus.
#[derive(Clone, Debug)]
pub enum ResourceEvent {
    /// The object behind this URI changed.
    Updated(String),
    /// The set returned by `resources/list` changed (an object was added or
    /// removed).
    ListChanged,
    /// The token was revoked: its open stream must end and its subscriptions
    /// are dropped.
    Revoked(String),
}

/// Per-token subscriptions and the one broadcast channel behind them.
#[derive(Debug)]
pub struct ResourceHub {
    subscriptions: Mutex<HashMap<String, HashSet<String>>>,
    events: broadcast::Sender<ResourceEvent>,
}

impl Default for ResourceHub {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceHub {
    pub fn new() -> Self {
        // Small and lossy like the tick bus: a client that lags can re-read
        // the object, so dropping an update must never block a write.
        let (events, _) = broadcast::channel(256);
        Self {
            subscriptions: Mutex::new(HashMap::new()),
            events,
        }
    }

    pub fn receiver(&self) -> broadcast::Receiver<ResourceEvent> {
        self.events.subscribe()
    }

    pub fn publish(&self, event: ResourceEvent) {
        // No stream open is fine: nothing to wake.
        let _ = self.events.send(event);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashSet<String>>> {
        self.subscriptions
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub(crate) fn subscribe(&self, token_id: &str, uri: &str) {
        self.lock()
            .entry(token_id.to_owned())
            .or_default()
            .insert(uri.to_owned());
    }

    pub(crate) fn unsubscribe(&self, token_id: &str, uri: &str) {
        let mut map = self.lock();
        if let Some(uris) = map.get_mut(token_id) {
            uris.remove(uri);
            if uris.is_empty() {
                map.remove(token_id);
            }
        }
    }

    /// Drop every subscription of a revoked token and end its open streams.
    pub(crate) fn revoke(&self, token_id: &str) {
        self.lock().remove(token_id);
        let _ = self
            .events
            .send(ResourceEvent::Revoked(token_id.to_owned()));
    }

    pub fn is_subscribed(&self, token_id: &str, uri: &str) -> bool {
        self.lock()
            .get(token_id)
            .is_some_and(|uris| uris.contains(uri))
    }

    /// Whether this token subscribed to anything at all: `list_changed` goes
    /// to every listening client, not only one that named a URI.
    pub fn has_any(&self, token_id: &str) -> bool {
        self.lock()
            .get(token_id)
            .is_some_and(|uris| !uris.is_empty())
    }
}

/// What a URI points at, after the template match.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Trade(String),
    Screenshots(String),
    Account(String),
    Equity(String),
    Lab(String),
    Symbol(String),
    Alerts,
    Sessions,
    CalendarToday,
    Strategy,
    DocIndicator,
    HistoryCoverage(Option<String>),
}

/// Match a concrete URI against the templates. A segment with a `/` left in it
/// is not an id, so `ocd://account/a/b` is unknown rather than account `a`.
fn target_of(uri: &str) -> Option<Target> {
    if uri == ALERTS_URI {
        return Some(Target::Alerts);
    }
    if uri == HISTORY_COVERAGE_URI {
        return Some(Target::HistoryCoverage(None));
    }
    if let Some(symbol) = uri.strip_prefix(HISTORY_COVERAGE_PREFIX) {
        return valid_id(symbol).then(|| Target::HistoryCoverage(Some(symbol.to_owned())));
    }
    if uri == SESSIONS_URI {
        return Some(Target::Sessions);
    }
    if uri == CALENDAR_TODAY_URI {
        return Some(Target::CalendarToday);
    }
    if uri == STRATEGY_URI {
        return Some(Target::Strategy);
    }
    if uri == DOC_INDICATOR_URI {
        return Some(Target::DocIndicator);
    }
    if let Some(rest) = uri.strip_prefix(TRADE_PREFIX) {
        return match rest.split_once('/') {
            Some((id, "screenshots")) if valid_id(id) => Some(Target::Screenshots(id.to_owned())),
            Some(_) => None,
            None if valid_id(rest) => Some(Target::Trade(rest.to_owned())),
            None => None,
        };
    }
    if let Some(rest) = uri.strip_prefix(ACCOUNT_PREFIX) {
        return match rest.split_once('/') {
            Some((id, "equity")) if valid_id(id) => Some(Target::Equity(id.to_owned())),
            Some(_) => None,
            None if valid_id(rest) => Some(Target::Account(rest.to_owned())),
            None => None,
        };
    }
    if let Some(rest) = uri.strip_prefix(LAB_PREFIX) {
        return match rest.split_once('/') {
            Some((id, "report")) if valid_id(id) => Some(Target::Lab(id.to_owned())),
            _ => None,
        };
    }
    if let Some(symbol) = uri.strip_prefix(SYMBOL_PREFIX) {
        return valid_id(symbol).then(|| Target::Symbol(symbol.to_owned()));
    }
    None
}

/// An id is one path segment of printable characters.
/// The scope a URI needs, matching the HTTP route behind it.
fn scope_of(target: &Target) -> &'static str {
    match target {
        // The equity record is the lab tools' data (`lab_equity`), so it takes
        // their scope, not the account row's `read`.
        Target::Trade(_) | Target::Screenshots(_) | Target::Lab(_) | Target::Equity(_) => "journal",
        _ => "read",
    }
}

fn rpc_error(code: i64, message: impl Into<String>) -> Value {
    json!({ "code": code, "message": message.into() })
}

fn unknown(uri: &str) -> Value {
    rpc_error(-32602, format!("unknown resource {uri:?}"))
}

fn refused(scope: &str) -> Value {
    json!({
        "code": -32001,
        "message": format!("the token does not carry the {scope:?} scope"),
        "data": { "scope": scope },
    })
}

fn api_error(error: ApiError) -> Value {
    let (code, message, status) = error.parts();
    if status == StatusCode::NOT_FOUND {
        rpc_error(-32002, message)
    } else {
        rpc_error(-32603, format!("{code}: {message}"))
    }
}

fn internal(error: impl std::fmt::Display) -> Value {
    rpc_error(-32603, format!("internal: {error}"))
}

/// `resources/templates/list`, filtered by the token's scopes.
pub(crate) fn templates(token: &TokenRow) -> Value {
    let rows = [
        (
            "ocd://journal/trade/{id}",
            "Journal trade",
            "One journal trade with its fills, notes, tags and attachment list.",
            "application/json",
            "journal",
        ),
        (
            "ocd://journal/trade/{id}/screenshots",
            "Trade screenshots",
            "The attachments linked to one trade.",
            "application/json",
            "journal",
        ),
        (
            "ocd://account/{id}",
            "Trading account",
            "One configured account and its last known balance state.",
            "application/json",
            "read",
        ),
        (
            "ocd://account/{id}/equity",
            "Account equity record",
            "The equity record of one paper or lab account, oldest first.",
            "application/json",
            "journal",
        ),
        (
            "ocd://lab/{id}/report",
            "Lab account report",
            "One paper lab account's page: settings, balance, positions and the equity curve.",
            "application/json",
            "journal",
        ),
        (
            "ocd://symbols/{symbol}",
            "Symbol",
            "One tradable symbol: contract size, tick size and costs.",
            "application/json",
            "read",
        ),
        (
            "ocd://history/coverage/{symbol}",
            "history_coverage",
            "Quality report for one history series: coverage, gaps, jumps and live overlap.",
            "application/json",
            "read",
        ),
    ];
    let templates: Vec<Value> = rows
        .into_iter()
        .filter(|(_, _, _, _, scope)| mcp::scope_allows(token, scope))
        .map(|(uri_template, name, description, mime_type, _)| {
            json!({
                "uriTemplate": uri_template,
                "name": name,
                "description": description,
                "mimeType": mime_type,
            })
        })
        .collect();
    json!({ "resourceTemplates": templates })
}

/// `resources/list`: the fixed resources plus the recent concrete objects.
pub(crate) async fn list(state: &AppState, token: &TokenRow) -> Result<Value, Value> {
    let mut resources = Vec::new();
    if mcp::scope_allows(token, "read") {
        resources.push(json!({
            "uri": SESSIONS_URI,
            "name": "Sessions",
            "description": "The configured trading sessions with local opening and closing times.",
            "mimeType": "application/json",
        }));
        resources.push(json!({
            "uri": STRATEGY_URI,
            "name": "Strategy rules",
            "description": "The owner's trading rules, in his words (markdown).",
            "mimeType": "text/markdown",
        }));
        resources.push(json!({
            "uri": CALENDAR_TODAY_URI,
            "name": "Calendar today",
            "description": "Economic calendar events for today (UTC).",
            "mimeType": "application/json",
        }));
        resources.push(json!({
            "uri": ALERTS_URI,
            "name": "Armed alerts",
            "description": "Price lines with an alert enabled.",
            "mimeType": "application/json",
        }));
        resources.push(json!({
            "uri": DOC_INDICATOR_URI,
            "name": "Indicator SDK",
            "description": "The indicator plugin contract and the SDK v1 script playbook (language rules, allowed functions, examples).",
            "mimeType": "text/markdown",
        }));
        resources.push(json!({
            "uri": HISTORY_COVERAGE_URI,
            "name": "history_coverage",
            "description": "History quality reports for every stored series: coverage, gaps, jumps and live overlap.",
            "mimeType": "application/json",
        }));

        // A lab account is its token's, so it is listed only in the journal
        // branch below; a read token must not even see another token's id.
        // 51.5: only the configured accounts this agent may read. Its own labs
        // are listed in the journal branch below.
        let visible = crate::agents::visible_accounts(state, token)
            .await
            .map_err(api_error)?;
        let ids: Vec<String> = visible
            .accounts
            .into_iter()
            .filter(|id| !id.is_empty())
            .collect();
        let accounts: Vec<(String, String)> = if ids.is_empty() {
            Vec::new()
        } else {
            let marks = vec!["?"; ids.len()].join(", ");
            let sql = format!(
                "SELECT id, label FROM accounts WHERE lab_owner IS NULL AND id IN ({marks}) \
                 ORDER BY label, id LIMIT 100"
            );
            let mut query = sqlx::query_as(&sql);
            for id in &ids {
                query = query.bind(id);
            }
            query.fetch_all(state.reader()).await.map_err(internal)?
        };
        for (id, label) in accounts {
            resources.push(json!({
                "uri": account_uri(&id),
                "name": label,
                "description": "Trading account",
                "mimeType": "application/json",
            }));
        }
    }
    if mcp::scope_allows(token, "journal") {
        // 51.5: the recent list holds only trades the agent may read, and an
        // accountless trade only when the agent is unrestricted.
        let visible = crate::agents::visible_accounts(state, token)
            .await
            .map_err(api_error)?;
        let ids = visible.accounts;
        let trades: Vec<(String, String)> = if ids.is_empty() && !visible.unassigned {
            Vec::new()
        } else {
            let marks = vec!["?"; ids.len()].join(", ");
            let filter = match (ids.is_empty(), visible.unassigned) {
                (true, _) => "account_id IS NULL".to_owned(),
                (false, true) => format!("(account_id IN ({marks}) OR account_id IS NULL)"),
                (false, false) => format!("account_id IN ({marks})"),
            };
            let owner_id = crate::users::resolve_owner_id(&state.pool).await;
            let effective = token.user_id.or(owner_id);
            let sql = format!(
                "SELECT id, symbol FROM trades WHERE {filter} \
                 AND COALESCE(user_id, ?) IS ? ORDER BY opened_at DESC, id DESC LIMIT 50"
            );
            let mut query = sqlx::query_as(&sql);
            for id in &ids {
                query = query.bind(id);
            }
            query = query.bind(owner_id).bind(effective);
            query.fetch_all(state.reader()).await.map_err(internal)?
        };
        for (id, symbol) in trades {
            resources.push(json!({
                "uri": trade_uri(&id),
                "name": format!("{symbol} {id}"),
                "description": "Journal trade",
                "mimeType": "application/json",
            }));
        }
        let labs: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, label FROM accounts WHERE lab_owner = ? AND user_id IS ? \
             ORDER BY created_at, id",
        )
        .bind(&token.id)
        .bind(token.user_id)
        .fetch_all(state.reader())
        .await
        .map_err(internal)?;
        for (id, label) in labs {
            resources.push(json!({
                "uri": lab_report_uri(&id),
                "name": label,
                "description": "Lab account report",
                "mimeType": "application/json",
            }));
        }
    }
    Ok(json!({ "resources": resources }))
}

/// `resources/read`: render one URI, capped. A JSON body that does not fit is
/// cut by [`mcp::capped`] and says `truncated`; markdown is cut with a marker.
pub(crate) async fn read(
    state: &AppState,
    token: &TokenRow,
    params: &Value,
) -> Result<Value, Value> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err(rpc_error(-32602, "`params.uri` is required"));
    };
    let Some(target) = target_of(uri) else {
        return Err(unknown(uri));
    };
    let scope = scope_of(&target);
    if !mcp::scope_allows(token, scope) {
        return Err(refused(scope));
    }
    let (mime, value) = render(state, token, target).await.map_err(api_error)?;
    let text = match value {
        Value::String(text) if mime == "text/markdown" => truncate_text(&text, mcp::CAP_BYTES),
        other => mcp::capped(other, mcp::CAP_BYTES).to_string(),
    };
    Ok(json!({
        "contents": [{ "uri": uri, "mimeType": mime, "text": text }]
    }))
}

/// Cut markdown at a char boundary and say so, instead of returning half a
/// document that looks complete.
fn truncate_text(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_owned();
    }
    let mut end = cap.saturating_sub(64);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n\n[truncated: {} of {} bytes]",
        &text[..end],
        end,
        text.len()
    )
}

/// 52.6 + 51.5: a configured account is visible when the agent's list names it
/// (an empty list means every account); a lab account only to its own token.
async fn account_visible(state: &AppState, token: &TokenRow, id: &str) -> Result<(), ApiError> {
    if crate::agents::account_visible(state, token, id).await? {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such account",
        ))
    }
}

/// The account a trade belongs to must be visible before its URI is.
async fn trade_visible(state: &AppState, token: &TokenRow, id: &str) -> Result<(), ApiError> {
    // 69.3: another user's trade is not there for this token at all.
    let row: Option<(Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT account_id, user_id FROM trades WHERE id = ?")
            .bind(id)
            .fetch_optional(state.reader())
            .await
            .map_err(ApiError::internal)?;
    let owner_id = crate::users::resolve_owner_id(&state.pool).await;
    let account = match row {
        Some((account, user_id)) if user_id.or(owner_id) == token.user_id.or(owner_id) => {
            Some(account)
        }
        Some(_) => None,
        None => None,
    };
    match account {
        Some(account) => mcp::trade_visible(state, token, account.as_deref()).await,
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such trade",
        )),
    }
}

async fn render(
    state: &AppState,
    token: &TokenRow,
    target: Target,
) -> Result<(&'static str, Value), ApiError> {
    let json = "application/json";
    match target {
        Target::Trade(id) => {
            trade_visible(state, token, &id).await?;
            let view = journal_api::get_trade(
                State(state.clone()),
                Some(mcp::token_auth(token)),
                axum::extract::Path(id),
            )
            .await?
            .0;
            Ok((
                json,
                serde_json::to_value(view).map_err(ApiError::internal)?,
            ))
        }
        Target::Screenshots(id) => {
            trade_visible(state, token, &id).await?;
            let rows = sqlx::query(
                "SELECT id, kind, tf, taken_at, mime, bytes, caption, pinned FROM attachments \
                 WHERE trade_id = ? ORDER BY pinned DESC, taken_at, id",
            )
            .bind(&id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?;
            let attachments: Vec<Value> = rows
                .into_iter()
                .map(|row| {
                    let id: String = row.get(0);
                    json!({
                        "id": id,
                        "url": format!("/api/journal/attachments/{id}"),
                        "kind": row.get::<String, _>(1),
                        "tf": row.get::<Option<String>, _>(2),
                        "takenAt": row.get::<i64, _>(3),
                        "mime": row.get::<String, _>(4),
                        "bytes": row.get::<i64, _>(5),
                        "caption": row.get::<Option<String>, _>(6),
                        "pinned": row.get::<i64, _>(7) != 0,
                    })
                })
                .collect();
            Ok((json, json!({ "attachments": attachments })))
        }
        Target::Account(id) => {
            account_visible(state, token, &id).await?;
            let view = accounts::get_one(
                State(state.clone()),
                Some(mcp::token_auth(token)),
                axum::extract::Path(id),
            )
            .await?
            .0;
            Ok((
                json,
                serde_json::to_value(view).map_err(ApiError::internal)?,
            ))
        }
        Target::Equity(id) => {
            account_visible(state, token, &id).await?;
            let rows: Vec<(i64, String, String, f64, f64)> = sqlx::query_as(
                "SELECT ts, period, kind, balance, equity FROM lab_equity WHERE account_id = ? \
                 ORDER BY ts, id",
            )
            .bind(&id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?;
            Ok((
                json,
                json!({
                    "account": id,
                    "curve": rows.into_iter().map(|(ts, period, kind, balance, equity)| json!({
                        "ts": ts,
                        "period": period,
                        "kind": kind,
                        "balance": balance,
                        "equity": equity,
                    })).collect::<Vec<_>>(),
                }),
            ))
        }
        Target::Lab(id) => {
            // 52.6's ownership rule applies to resources too: another token's
            // lab account is not_found, not a readable page.
            mcp::lab_owned(state, token, &id).await?;
            let view = lab_api::get(
                State(state.clone()),
                Some(mcp::token_auth(token)),
                axum::extract::Path(id),
            )
            .await?
            .0;
            Ok((json, view))
        }
        Target::Symbol(symbol) => {
            let (_, axum::Json(list)) = market::symbols(State(state.clone())).await?;
            let found: Vec<Value> = list
                .into_iter()
                .filter(|row| {
                    row.id.eq_ignore_ascii_case(&symbol) || row.name.eq_ignore_ascii_case(&symbol)
                })
                .map(|row| serde_json::to_value(row).unwrap_or(Value::Null))
                .collect();
            Ok((json, json!({ "symbols": found })))
        }
        Target::HistoryCoverage(symbol) => {
            let store = state.history();
            let series = store.list_series().await.map_err(ApiError::internal)?;
            let symbol_specific = symbol.is_some();
            let chosen: Vec<_> = match symbol {
                Some(symbol) => series
                    .into_iter()
                    .filter(|series| series.symbol.eq_ignore_ascii_case(&symbol))
                    .collect(),
                None => series,
            };
            if chosen.is_empty() && symbol_specific {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "unknown_symbol",
                    "no history series for that symbol",
                ));
            }
            let mut reports = Vec::new();
            for series in chosen {
                let Some(source) = series.sources.first().cloned() else {
                    continue;
                };
                let Some((from, to)) = store
                    .bounds(&series.symbol, &source)
                    .await
                    .map_err(ApiError::internal)?
                else {
                    continue;
                };
                if to > from {
                    reports.push(
                        crate::history_quality::report(
                            state,
                            &series.symbol,
                            Some(&source),
                            from,
                            to + 60,
                            None,
                            &[],
                        )
                        .await?,
                    );
                }
            }
            Ok((json, json!({ "reports": reports })))
        }
        Target::Alerts => {
            let value = mcp::armed_alerts(state, token.user_id)
                .await
                .map_err(ApiError::internal)?;
            Ok((json, value))
        }
        Target::Sessions => {
            let sessions = crate::sessions::load(&state.pool, &state.sessions_config()).await;
            let rows: Vec<Value> = sessions
                .list()
                .iter()
                .map(|session| {
                    let (start, end) = session.minutes();
                    json!({
                        "id": session.id,
                        "label": session.label,
                        "start": format!("{:02}:{:02}", start / 60, start % 60),
                        "end": format!("{:02}:{:02}", end / 60, end % 60),
                        "timezone": session.tz.to_string(),
                    })
                })
                .collect();
            Ok((json, json!({ "sessions": rows })))
        }
        Target::CalendarToday => {
            let now = now_seconds();
            let start = now - now.rem_euclid(86_400);
            let events = calendar::query(state.reader(), start, start + 86_400, &[], &[])
                .await
                .map_err(ApiError::internal)?;
            Ok((json, json!({ "events": events })))
        }
        Target::Strategy => {
            let text = kv::get_value(&state.pool, token.user_id, STRATEGY_KEY)
                .await
                .map_err(ApiError::internal)?
                .unwrap_or_else(|| {
                    "# Strategy rules\n\nNothing written yet. The owner edits this in \
                     Settings → Strategy.\n"
                        .to_owned()
                });
            Ok(("text/markdown", Value::String(text)))
        }
        Target::DocIndicator => {
            let mut text = INDICATOR_SDK.to_owned();
            text.push_str("\n\n---\n\n");
            text.push_str(include_str!("../../../../docs/INDICATOR_SDK.md"));
            Ok(("text/markdown", Value::String(text)))
        }
    }
}

/// `resources/subscribe`: validate the URI and this token's scope, then
/// remember it.
pub(crate) async fn subscribe(
    state: &AppState,
    token: &TokenRow,
    params: &Value,
) -> Result<Value, Value> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err(rpc_error(-32602, "`params.uri` is required"));
    };
    let Some(target) = target_of(uri) else {
        return Err(unknown(uri));
    };
    let scope = scope_of(&target);
    if !mcp::scope_allows(token, scope) {
        return Err(refused(scope));
    }
    // 51.5: a URI the token cannot read is not subscribable either, or the
    // notifications would leak that an account or trade exists.
    visible_or_not_found(state, token, &target)
        .await
        .map_err(api_error)?;
    state.resources.subscribe(&token.id, uri);
    Ok(json!({}))
}

/// The visibility half of `render`, reused by `subscribe` so the two cannot
/// drift apart.
async fn visible_or_not_found(
    state: &AppState,
    token: &TokenRow,
    target: &Target,
) -> Result<(), ApiError> {
    match target {
        Target::Account(id) | Target::Equity(id) => account_visible(state, token, id).await,
        Target::Trade(id) | Target::Screenshots(id) => trade_visible(state, token, id).await,
        Target::Lab(id) => mcp::lab_owned(state, token, id).await,
        _ => Ok(()),
    }
}

/// `resources/unsubscribe`: forget it; unsubscribing twice is not an error.
pub(crate) fn unsubscribe(
    state: &AppState,
    token: &TokenRow,
    params: &Value,
) -> Result<Value, Value> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err(rpc_error(-32602, "`params.uri` is required"));
    };
    if target_of(uri).is_none() {
        return Err(unknown(uri));
    }
    state.resources.unsubscribe(&token.id, uri);
    Ok(json!({}))
}

/// `GET /mcp`: the stream that carries resource notifications. One event per
/// change, only for the token that subscribed, so a client never sees a
/// duplicate and never hears about someone else's resource.
pub(crate) async fn stream(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let token = match api_tokens::bearer_token(&state.pool, &headers).await {
        Ok(Some(token)) => token,
        Ok(None) => return mcp::unauthorized(),
        Err(error) => {
            let (code, message, status) = error.parts();
            return (
                status,
                axum::Json(json!({ "error": { "code": code, "message": message } })),
            )
                .into_response();
        }
    };
    // 51.12: the stream is an admitted call too — one slot of the rate limit
    // and the daily quota, and one audit row — or the class in `openapi` is a
    // claim the router does not keep.
    if let Err(error) = crate::agents::admit(&state, &token).await {
        return error.into_response();
    }
    if let Err(error) = crate::audit::record_for(
        &state.pool,
        token.user_id,
        &crate::agents::actor(&token.id),
        "api.call",
        None,
        json!({ "method": "GET", "path": "/mcp", "scope": "read", "stream": true }),
        "ok",
    )
    .await
    {
        tracing::warn!("audit write failed for the mcp stream: {error}");
    }
    let hub = state.resources.clone();
    let token_id = token.id;
    let receiver = hub.receiver();
    let events = stream::unfold(
        (receiver, hub, token_id),
        |(mut receiver, hub, token_id)| async move {
            loop {
                match receiver.recv().await {
                    Ok(ResourceEvent::Updated(uri)) => {
                        if hub.is_subscribed(&token_id, &uri) {
                            let event = Event::default().data(
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "notifications/resources/updated",
                                    "params": { "uri": uri },
                                })
                                .to_string(),
                            );
                            return Some((Ok::<_, Infallible>(event), (receiver, hub, token_id)));
                        }
                    }
                    Ok(ResourceEvent::ListChanged) => {
                        if hub.has_any(&token_id) {
                            let event = Event::default().data(
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "notifications/resources/list_changed",
                                })
                                .to_string(),
                            );
                            return Some((Ok::<_, Infallible>(event), (receiver, hub, token_id)));
                        }
                    }
                    Ok(ResourceEvent::Revoked(id)) => {
                        if id == token_id {
                            return None;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );
    Sse::new(events)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_match_the_templates() {
        assert_eq!(
            target_of("ocd://journal/trade/t-1"),
            Some(Target::Trade("t-1".to_owned()))
        );
        assert_eq!(
            target_of("ocd://journal/trade/t-1/screenshots"),
            Some(Target::Screenshots("t-1".to_owned()))
        );
        assert_eq!(
            target_of("ocd://account/a-1/equity"),
            Some(Target::Equity("a-1".to_owned()))
        );
        assert_eq!(
            target_of("ocd://lab/l-1/report"),
            Some(Target::Lab("l-1".to_owned()))
        );
        assert_eq!(
            target_of("ocd://symbols/EURUSD"),
            Some(Target::Symbol("EURUSD".to_owned()))
        );
        assert_eq!(target_of("ocd://strategy/rules"), Some(Target::Strategy));
        assert_eq!(
            target_of("ocd://docs/indicator-sdk"),
            Some(Target::DocIndicator)
        );
        // One segment only: a traversal or an extra path part is unknown.
        assert_eq!(target_of("ocd://account/a/b"), None);
        assert_eq!(target_of("ocd://account/../etc"), None);
        assert_eq!(target_of("ocd://nothing"), None);
    }

    #[test]
    fn journal_uris_need_the_journal_scope() {
        assert_eq!(scope_of(&Target::Trade("x".to_owned())), "journal");
        assert_eq!(scope_of(&Target::Screenshots("x".to_owned())), "journal");
        assert_eq!(scope_of(&Target::Lab("x".to_owned())), "journal");
        assert_eq!(scope_of(&Target::Account("x".to_owned())), "read");
        assert_eq!(scope_of(&Target::Equity("x".to_owned())), "journal");
        assert_eq!(scope_of(&Target::Strategy), "read");
        assert_eq!(scope_of(&Target::DocIndicator), "read");
    }

    #[test]
    fn long_markdown_is_cut_with_a_marker() {
        let text = "a".repeat(1000);
        let cut = truncate_text(&text, 100);
        assert!(cut.len() < 300, "{}", cut.len());
        assert!(cut.contains("[truncated:"));
        assert_eq!(truncate_text("short", 100), "short");
    }

    #[test]
    fn a_subscription_is_per_token() {
        let hub = ResourceHub::new();
        hub.subscribe("token-a", STRATEGY_URI);
        assert!(hub.is_subscribed("token-a", STRATEGY_URI));
        assert!(!hub.is_subscribed("token-b", STRATEGY_URI));
        assert!(hub.has_any("token-a"));
        assert!(!hub.has_any("token-b"));
        hub.unsubscribe("token-a", STRATEGY_URI);
        assert!(!hub.has_any("token-a"));
        hub.subscribe("token-c", STRATEGY_URI);
        hub.revoke("token-c");
        assert!(!hub.is_subscribed("token-c", STRATEGY_URI));
        // The revocation event is visible to an existing receiver.
        let mut rx = hub.receiver();
        hub.subscribe("token-d", STRATEGY_URI);
        hub.revoke("token-d");
        match rx.try_recv().expect("event") {
            ResourceEvent::Revoked(id) => assert_eq!(id, "token-d"),
            other => panic!("unexpected event {other:?}"),
        }
    }
}

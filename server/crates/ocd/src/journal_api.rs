//! Journal HTTP routes (docs/ROADMAP.md → 42.3).
//!
//! Reads need the `read` scope (or `journal`), writes need `journal`; a cookie
//! session passes both. Filters, paging and the tag/note endpoints live here;
//! the arithmetic stays in `oc_core::journal` and the ingest in
//! `journal::JournalService`.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use crate::{
    auth::ApiError,
    journal::{JournalService, ManualTrade},
    now_seconds, AppState,
};

fn journal(state: &AppState) -> JournalService {
    JournalService::new(state.pool.clone()).with_captures(state.captures())
}

pub(crate) fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such record")
}

fn conflict(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "conflict", message)
}

const TRADE_COLUMNS: &str = "id, account_id, symbol, side, opened_at, closed_at, status, \
     tick_size, lots_total, entry_avg, exit_avg, initial_stop, initial_take, risk_amount, \
     gross, commission, swap, net, r_multiple, mae, mfe, pending_context, session, weekday, \
     setup, rating, starred, source, run_id, close_time_unknown, entry_time_unknown, \
     costs_unknown, created_at, updated_at";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TradeView {
    pub id: String,
    pub account_id: Option<String>,
    pub symbol: String,
    pub side: String,
    pub opened_at: i64,
    pub closed_at: Option<i64>,
    pub status: String,
    pub lots_total: f64,
    pub entry_avg: f64,
    pub exit_avg: Option<f64>,
    pub initial_stop: Option<f64>,
    pub initial_take: Option<f64>,
    pub risk_amount: Option<f64>,
    pub gross: f64,
    pub commission: f64,
    pub swap: f64,
    pub net: f64,
    pub r_multiple: Option<f64>,
    pub mae: Option<f64>,
    pub mfe: Option<f64>,
    pub mae_ticks: Option<f64>,
    pub mfe_ticks: Option<f64>,
    pub mae_r: Option<f64>,
    pub mfe_r: Option<f64>,
    pub pending_context: bool,
    pub session: Option<String>,
    pub weekday: Option<i64>,
    pub setup: Option<String>,
    pub rating: Option<i64>,
    pub starred: bool,
    pub source: String,
    /// The recorded run a `source=backtest` trade came from (56.8).
    pub run_id: Option<String>,
    /// 78.2: the replay session a paper trade came from, when linked.
    pub session_id: Option<String>,
    pub close_time_unknown: bool,
    /// The venue never said when this trade entered (70.26 (5)).
    pub entry_time_unknown: bool,
    /// The venue never said what this trade cost (70.17).
    pub costs_unknown: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub tags: Vec<TagView>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagView {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FillView {
    ts: i64,
    kind: String,
    side: String,
    price: f64,
    lots: f64,
    gross: f64,
    commission: f64,
    swap: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteView {
    id: String,
    ts: i64,
    body_md: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentView {
    id: String,
    kind: String,
    tf: Option<String>,
    taken_at: Option<i64>,
    mime: String,
    bytes: i64,
    caption: Option<String>,
    pinned: bool,
    fidelity: String,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailView {
    #[serde(flatten)]
    trade: TradeView,
    /// The chart as it was at entry (42.7), absent on old rows.
    view_state: Option<Value>,
    fills: Vec<FillView>,
    notes: Vec<NoteView>,
    attachments: Vec<AttachmentView>,
}

impl DetailView {
    /// 51.5: the account the trade belongs to, for the agent's visibility
    /// check. `None` is a trade with no account (an import without one).
    pub(crate) fn account_id(&self) -> Option<&str> {
        self.trade.account_id.as_deref()
    }
}

/// Ticks in the table, display prices on the wire.
fn trade_view(row: &sqlx::sqlite::SqliteRow, tick: f64) -> TradeView {
    let price = |ticks: i64| ticks as f64 * tick;
    let side: String = row.get("side");
    let entry = price(row.get("entry_avg"));
    let sign = if side == "sell" { -1.0 } else { 1.0 };
    let signed = |price: f64| (price - entry) / tick * sign;
    let mae = row.get::<Option<i64>, _>("mae").map(price);
    let mfe = row.get::<Option<i64>, _>("mfe").map(price);
    let stop = row.get::<Option<i64>, _>("initial_stop").map(price);
    let risk_ticks = stop
        .map(|stop| (entry - stop).abs() / tick)
        .filter(|ticks| *ticks > 0.0);
    let in_r = |ticks: Option<f64>| ticks.zip(risk_ticks).map(|(ticks, risk)| ticks / risk);
    let mae_ticks = mae.map(signed);
    let mfe_ticks = mfe.map(signed);
    TradeView {
        id: row.get("id"),
        account_id: row.get("account_id"),
        symbol: row.get("symbol"),
        side: side.clone(),
        opened_at: row.get("opened_at"),
        closed_at: row.get("closed_at"),
        status: row.get("status"),
        lots_total: row.get("lots_total"),
        entry_avg: price(row.get("entry_avg")),
        exit_avg: row.get::<Option<i64>, _>("exit_avg").map(price),
        initial_stop: row.get::<Option<i64>, _>("initial_stop").map(price),
        initial_take: row.get::<Option<i64>, _>("initial_take").map(price),
        risk_amount: row.get("risk_amount"),
        gross: row.get("gross"),
        commission: row.get("commission"),
        swap: row.get("swap"),
        net: row.get("net"),
        r_multiple: row.get("r_multiple"),
        mae,
        mfe,
        mae_ticks,
        mfe_ticks,
        mae_r: in_r(mae_ticks),
        mfe_r: in_r(mfe_ticks),
        pending_context: row.get::<i64, _>("pending_context") != 0,
        session: row.get("session"),
        weekday: row.get("weekday"),
        setup: row.get("setup"),
        rating: row.get("rating"),
        starred: row.get::<i64, _>("starred") != 0,
        source: row.get("source"),
        run_id: row.get("run_id"),
        session_id: row.try_get("replay_session_id").ok().flatten(),
        close_time_unknown: row.get::<i64, _>("close_time_unknown") != 0,
        entry_time_unknown: row.get::<i64, _>("entry_time_unknown") != 0,
        costs_unknown: row.get::<i64, _>("costs_unknown") != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        tags: Vec::new(),
    }
}

async fn tags_of(pool: &SqlitePool, trade: &str) -> Result<Vec<TagView>, ApiError> {
    let rows = sqlx::query(
        "SELECT t.id, t.name, t.color FROM tags t JOIN trade_tags tt ON tt.tag_id = t.id \
         WHERE tt.trade_id = ? ORDER BY t.name",
    )
    .bind(trade)
    .fetch_all(pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| TagView {
            id: row.get(0),
            name: row.get(1),
            color: row.get(2),
        })
        .collect())
}

fn tick_size(row: &sqlx::sqlite::SqliteRow) -> Result<f64, ApiError> {
    let raw: String = row.try_get("tick_size").map_err(ApiError::internal)?;
    let value: f64 = raw
        .parse()
        .ok()
        .filter(|value: &f64| value.is_finite() && *value > 0.0)
        .ok_or_else(|| ApiError::internal("the trade has an invalid tick size"))?;
    Ok(value)
}

async fn load(
    pool: &SqlitePool,
    user_id: Option<i64>,
    id: &str,
) -> Result<Option<TradeView>, ApiError> {
    let row = match user_id {
        Some(user_id) => sqlx::query(&format!(
            "SELECT {TRADE_COLUMNS},              (SELECT rt.session_id FROM replay_session_trades rt WHERE rt.trade_id = trades.id               LIMIT 1) AS replay_session_id              FROM trades WHERE id = ? AND user_id = ?"
        ))
        .bind(id)
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map_err(ApiError::internal)?,
        None => sqlx::query(&format!(
            "SELECT {TRADE_COLUMNS},              (SELECT rt.session_id FROM replay_session_trades rt WHERE rt.trade_id = trades.id               LIMIT 1) AS replay_session_id              FROM trades WHERE id = ?"
        ))
        .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(ApiError::internal)?,
    };
    let Some(row) = row else {
        return Ok(None);
    };
    let mut view = trade_view(&row, tick_size(&row)?);
    view.tags = tags_of(pool, id).await?;
    Ok(Some(view))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TradeQuery {
    /// Comma-separated account ids.
    pub accounts: Option<String>,
    pub group: Option<String>,
    pub symbol: Option<String>,
    pub tag: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub side: Option<String>,
    /// `win`, `loss` or `be`.
    pub result: Option<String>,
    pub source: Option<String>,
    /// 77.2: join paper and broker rows in the Journal view. Absent keeps the
    /// pre-77.2 default of broker-only all-accounts statistics.
    pub include_paper: Option<bool>,
    /// One recorded run's trades (56.8), `?run=run1700000000`.
    pub run: Option<String>,
    pub setup: Option<String>,
    pub starred: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// `tag`, `session`, `weekday`, `hour`, `symbol`, `setup`, `account` or
    /// `month`. Only `/stats` reads it.
    pub group_by: Option<String>,
    /// 51.5: set only by the MCP dispatcher — the accounts the agent may read.
    /// `serde(skip)` keeps a client from setting it itself.
    #[serde(skip)]
    pub visible_accounts: Option<Vec<String>>,
    /// 69.3: the acting user, set by handlers/dispatcher like `visible_accounts`.
    #[serde(skip)]
    pub user_id: Option<i64>,
    /// 51.5: whether accountless (owner-imported) trades are in scope. True for
    /// an unrestricted agent, false for a restricted one.
    #[serde(skip)]
    pub include_unassigned: bool,
}

const SOURCES: [&str; 5] = ["broker", "manual", "import", "backtest", "paper"];

pub(crate) fn where_of(query: &TradeQuery) -> Result<(String, Vec<String>), ApiError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut binds: Vec<String> = Vec::new();

    // 69.3: a user's journal is his alone; no filter may widen past it. The
    // group subquery below joins `accounts`, so it is scoped the same way.
    if let Some(user_id) = query.user_id {
        clauses.push("user_id = ?".to_owned());
        binds.push(user_id.to_string());
    }

    if let Some(accounts) = query.accounts.as_deref() {
        let ids: Vec<&str> = accounts
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .collect();
        if !ids.is_empty() {
            let marks = vec!["?"; ids.len()].join(", ");
            clauses.push(format!("account_id IN ({marks})"));
            binds.extend(ids.into_iter().map(str::to_owned));
        }
    }
    // 51.5: the agent's visible set is an AND, on every reader of this query.
    // It excludes other tokens' labs even when the agent's list is empty.
    if let Some(ids) = &query.visible_accounts {
        if ids.is_empty() {
            clauses.push(if query.include_unassigned {
                "account_id IS NULL".to_owned()
            } else {
                "0 = 1".to_owned()
            });
        } else {
            let marks = vec!["?"; ids.len()].join(", ");
            clauses.push(if query.include_unassigned {
                format!("(account_id IN ({marks}) OR account_id IS NULL)")
            } else {
                format!("account_id IN ({marks})")
            });
            binds.extend(ids.iter().cloned());
        }
    }
    if let Some(group) = &query.group {
        match query.user_id {
            Some(user_id) => {
                clauses.push(
                    "account_id IN (SELECT id FROM accounts WHERE group_name = ? AND user_id = ?)"
                        .to_owned(),
                );
                binds.push(group.clone());
                binds.push(user_id.to_string());
            }
            None => {
                clauses.push(
                    "account_id IN (SELECT id FROM accounts WHERE group_name = ?)".to_owned(),
                );
                binds.push(group.clone());
            }
        }
    }
    if let Some(symbol) = &query.symbol {
        clauses.push("symbol = ?".to_owned());
        binds.push(symbol.clone());
    }
    if let Some(run) = &query.run {
        clauses.push("run_id = ?".to_owned());
        binds.push(run.clone());
    }
    if let Some(tag) = &query.tag {
        clauses.push(
            "id IN (SELECT tt.trade_id FROM trade_tags tt JOIN tags t ON t.id = tt.tag_id \
             WHERE t.name = ?)"
                .to_owned(),
        );
        binds.push(tag.clone());
    }
    if let Some(from) = query.from {
        clauses.push("opened_at >= ?".to_owned());
        binds.push(from.to_string());
    }
    if let Some(to) = query.to {
        clauses.push("opened_at <= ?".to_owned());
        binds.push(to.to_string());
    }
    if let Some(side) = &query.side {
        if side != "buy" && side != "sell" {
            return Err(bad("side must be `buy` or `sell`"));
        }
        clauses.push("side = ?".to_owned());
        binds.push(side.clone());
    }
    if let Some(result) = &query.result {
        let clause = match result.as_str() {
            "win" => "status = 'closed' AND net > 0",
            "loss" => "status = 'closed' AND net < 0",
            "be" => "status = 'closed' AND net = 0",
            _ => return Err(bad("result must be `win`, `loss` or `be`")),
        };
        clauses.push(clause.to_owned());
    }
    if let Some(source) = &query.source {
        if !SOURCES.contains(&source.as_str()) {
            return Err(bad("unknown source"));
        }
        clauses.push("source = ?".to_owned());
        binds.push(source.clone());
    } else if query.accounts.is_none() && !query.include_paper.unwrap_or(false) {
        // 73.15: paper fills stay out of the default (real) journal view;
        // `?source=paper`, `?includePaper=true` or an explicit paper account
        // asks for them.
        clauses.push("source <> 'paper'".to_owned());
    }
    if let Some(setup) = &query.setup {
        clauses.push("setup = ?".to_owned());
        binds.push(setup.clone());
    }
    match query.starred {
        Some(true) => clauses.push("starred = 1".to_owned()),
        Some(false) => clauses.push("starred = 0".to_owned()),
        None => {}
    }

    let where_sql = if clauses.is_empty() {
        "1 = 1".to_owned()
    } else {
        clauses.join(" AND ")
    };
    Ok((where_sql, binds))
}

async fn handler_user(
    state: &AppState,
    auth: Option<&crate::auth::AuthInfo>,
) -> Result<i64, ApiError> {
    crate::auth::acting_user(state, auth).await
}

/// `GET /api/journal/trades`: newest first, ties broken by id, so paging is
/// stable while trades keep arriving.
pub async fn list_trades(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Query(mut query): Query<TradeQuery>,
) -> Result<Json<Value>, ApiError> {
    query.user_id = Some(handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?);
    let (where_sql, binds) = where_of(&query)?;
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let offset = query.offset.unwrap_or(0).max(0);

    let count_sql = format!("SELECT COUNT(*) FROM trades WHERE {where_sql}");
    let mut count = sqlx::query_scalar::<_, i64>(&count_sql);
    for bind in &binds {
        count = count.bind(bind);
    }
    let total = count
        .fetch_one(state.reader())
        .await
        .map_err(ApiError::internal)?;

    let list_sql = format!(
        "SELECT {TRADE_COLUMNS},          (SELECT rt.session_id FROM replay_session_trades rt WHERE rt.trade_id = trades.id \
          LIMIT 1) AS replay_session_id \
         FROM trades WHERE {where_sql} \
         ORDER BY opened_at DESC, id DESC LIMIT ? OFFSET ?"
    );
    let mut list = sqlx::query(&list_sql);
    for bind in &binds {
        list = list.bind(bind);
    }
    let rows = list
        .bind(limit)
        .bind(offset)
        .fetch_all(state.reader())
        .await
        .map_err(ApiError::internal)?;

    let mut trades = Vec::with_capacity(rows.len());
    for row in rows {
        let mut view = trade_view(&row, tick_size(&row)?);
        view.tags = tags_of(state.reader(), &view.id).await?;
        trades.push(view);
    }
    Ok(Json(json!({
        "trades": trades,
        "total": total,
        "limit": limit,
        "offset": offset,
    })))
}

/// `GET /api/journal/trades/:id`: the row plus fills, notes and attachments.
pub async fn get_trade(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<DetailView>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let Some(trade) = load(&state.pool, Some(user_id), &id).await? else {
        return Err(not_found());
    };
    // The row's own tick size is what the fills were stored at.
    let tick_size: f64 =
        sqlx::query_scalar::<_, String>("SELECT tick_size FROM trades WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?
            .parse()
            .ok()
            .filter(|tick: &f64| tick.is_finite() && *tick > 0.0)
            .ok_or_else(|| ApiError::internal("the trade has an invalid tick size"))?;
    let fills = sqlx::query(
        "SELECT ts, kind, side, price, lots, gross, commission, swap FROM trade_fills \
         WHERE trade_id = ? ORDER BY ts, id",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|row| FillView {
        ts: row.get(0),
        kind: row.get(1),
        side: row.get(2),
        price: row.get::<i64, _>(3) as f64 * tick_size,
        lots: row.get(4),
        gross: row.get(5),
        commission: row.get(6),
        swap: row.get(7),
    })
    .collect();

    let notes = sqlx::query("SELECT id, ts, body_md FROM notes WHERE trade_id = ? ORDER BY ts, id")
        .bind(&id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .into_iter()
        .map(|row| NoteView {
            id: row.get(0),
            ts: row.get(1),
            body_md: row.get(2),
        })
        .collect();

    // A capture is shared by every trade linked to its request (42.9).
    let attachments = sqlx::query(
        "SELECT a.id, a.kind, a.tf, a.taken_at, a.mime, a.bytes, a.caption, a.pinned, \
         a.fidelity FROM attachments a \
         LEFT JOIN trade_captures tc ON tc.request_id = a.capture_id \
         WHERE a.trade_id = ? OR tc.trade_id = ? \
         GROUP BY a.id ORDER BY a.pinned DESC, a.taken_at, a.id",
    )
    .bind(&id)
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .into_iter()
    .map(|row| {
        let attachment_id: String = row.get(0);
        AttachmentView {
            url: format!("/api/journal/attachments/{attachment_id}"),
            id: attachment_id,
            kind: row.get(1),
            tf: row.get(2),
            taken_at: row.get(3),
            mime: row.get(4),
            bytes: row.get(5),
            caption: row.get(6),
            pinned: row.get::<i64, _>(7) != 0,
            fidelity: row.get(8),
        }
    })
    .collect();

    let view_state: Option<String> =
        sqlx::query_scalar("SELECT view_state FROM trades WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(DetailView {
        trade,
        view_state: view_state.and_then(|raw| serde_json::from_str(&raw).ok()),
        fills,
        notes,
        attachments,
    }))
}

pub(crate) const GROUPS: [&str; 8] = [
    "tag", "session", "weekday", "hour", "symbol", "setup", "account", "month",
];

/// `GET /api/journal/stats`: the same filters as the list, summarised, and
/// optionally grouped. Open trades are excluded by `summarize`.
pub async fn stats(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Query(mut query): Query<TradeQuery>,
) -> Result<Json<Value>, ApiError> {
    query.user_id = Some(handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?);
    let group_by = query.group_by.as_deref();
    if let Some(group) = group_by {
        if !GROUPS.contains(&group) {
            return Err(bad("unknown groupBy"));
        }
    }
    let (where_sql, binds) = where_of(&query)?;
    let rows_sql = format!(
        "SELECT id, account_id, opened_at, closed_at, gross, net, r_multiple, session, \
         weekday, setup, symbol, close_time_unknown, entry_time_unknown, costs_unknown \
         FROM trades WHERE {where_sql} \
         ORDER BY opened_at, id"
    );
    let mut select = sqlx::query(&rows_sql);
    for bind in &binds {
        select = select.bind(bind);
    }
    let rows = select
        .fetch_all(state.reader())
        .await
        .map_err(ApiError::internal)?;

    // account id → timezone, for hour/month grouping.
    let accounts: std::collections::HashMap<String, String> = match query.user_id {
        Some(user_id) => sqlx::query_as("SELECT id, timezone FROM accounts WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?
            .into_iter()
            .collect(),
        None => sqlx::query_as("SELECT id, timezone FROM accounts")
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?
            .into_iter()
            .collect(),
    };
    let tags: std::collections::HashMap<String, Vec<String>> = if group_by == Some("tag") {
        let mut map: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        let rows = match query.user_id {
            Some(user_id) => sqlx::query(
                "SELECT tt.trade_id, t.name FROM trade_tags tt JOIN tags t ON t.id = tt.tag_id \
                 WHERE t.user_id = ?",
            )
            .bind(user_id)
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?,
            None => sqlx::query(
                "SELECT tt.trade_id, t.name FROM trade_tags tt JOIN tags t ON t.id = tt.tag_id",
            )
            .fetch_all(state.reader())
            .await
            .map_err(ApiError::internal)?,
        };
        for row in rows {
            map.entry(row.get::<String, _>(0))
                .or_default()
                .push(row.get::<String, _>(1));
        }
        map
    } else {
        std::collections::HashMap::new()
    };

    let mut trades = Vec::with_capacity(rows.len());
    let mut grouped: std::collections::BTreeMap<String, Vec<oc_core::journal_stats::TradeResult>> =
        std::collections::BTreeMap::new();
    for row in rows {
        let id: String = row.get("id");
        let account: Option<String> = row.get("account_id");
        let opened_at: i64 = row.get("opened_at");
        let timezone = account
            .as_deref()
            .and_then(|account| accounts.get(account))
            .map(String::as_str)
            .unwrap_or("UTC");
        let result = oc_core::journal_stats::TradeResult {
            opened_at,
            closed_at: row.get("closed_at"),
            close_time_unknown: row.get::<i64, _>("close_time_unknown") != 0,
            entry_time_unknown: row.get::<i64, _>("entry_time_unknown") != 0,
            costs_unknown: row.get::<i64, _>("costs_unknown") != 0,
            gross: row.get("gross"),
            net: row.get("net"),
            r_multiple: row.get("r_multiple"),
        };
        if let Some(group) = group_by {
            let key = match group {
                "tag" => {
                    for tag in tags.get(&id).into_iter().flatten() {
                        grouped.entry(tag.clone()).or_default().push(result.clone());
                    }
                    None
                }
                "account" => Some(account.clone().unwrap_or_else(|| "none".to_owned())),
                "session" => Some(
                    row.get::<Option<String>, _>("session")
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                "setup" => Some(
                    row.get::<Option<String>, _>("setup")
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                "weekday" if result.entry_time_unknown => Some(
                    row.get::<Option<i64>, _>("weekday")
                        .map(|day| day.to_string())
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                "weekday" => Some(
                    row.get::<Option<i64>, _>("weekday")
                        .or_else(|| oc_core::sessions::weekday_in(timezone, opened_at))
                        .map(|day| day.to_string())
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                "hour" if result.entry_time_unknown => Some("none".to_owned()),
                "hour" => Some(
                    oc_core::sessions::hour_of_day_in(timezone, opened_at)
                        .map(|hour| hour.to_string())
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                "month" if result.entry_time_unknown => Some("none".to_owned()),
                "month" => Some(
                    oc_core::sessions::month_in(timezone, opened_at)
                        .unwrap_or_else(|| "none".to_owned()),
                ),
                _ => Some(row.get::<String, _>("symbol")),
            };
            if let Some(key) = key {
                grouped.entry(key).or_default().push(result.clone());
            }
        }
        trades.push(result);
    }

    let overall = oc_core::journal_stats::summarize(&trades);
    let mut body = json!({ "stats": overall });
    if let Some(group) = group_by {
        let groups: Vec<Value> = grouped
            .into_iter()
            .map(|(key, trades)| {
                json!({ "key": key, "stats": oc_core::journal_stats::summarize(&trades) })
            })
            .collect();
        body["groupBy"] = json!(group);
        body["groups"] = json!(groups);
    }
    Ok(Json(body))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchBody {
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub rating: Option<i64>,
    #[serde(default)]
    pub starred: Option<bool>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

/// `PATCH /api/journal/trades/:id`: setup, rating, star and the whole tag list.
pub async fn patch_trade(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    if load(&state.pool, Some(user_id), &id).await?.is_none() {
        return Err(not_found());
    }
    if let Some(rating) = body.rating {
        if !(0..=5).contains(&rating) {
            return Err(bad("rating is 1..5, or 0 to clear"));
        }
        sqlx::query("UPDATE trades SET rating = ?, updated_at = ? WHERE id = ? AND user_id = ?")
            .bind((rating != 0).then_some(rating))
            .bind(now_seconds())
            .bind(&id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(setup) = &body.setup {
        let setup = setup.trim();
        sqlx::query("UPDATE trades SET setup = ?, updated_at = ? WHERE id = ? AND user_id = ?")
            .bind((!setup.is_empty()).then_some(setup))
            .bind(now_seconds())
            .bind(&id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(starred) = body.starred {
        sqlx::query("UPDATE trades SET starred = ?, updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(i64::from(starred))
            .bind(now_seconds())
            .bind(&id)
            .bind(user_id)
            .execute(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    }
    if let Some(tags) = &body.tags {
        journal(&state).set_tags(&id, tags).await.map_err(bad)?;
    }
    let trade = load(&state.pool, Some(user_id), &id)
        .await?
        .ok_or_else(not_found)?;
    // 51.2: one event per change, after the write.
    state.resource_changed(crate::mcp_resources::trade_uri(&id));
    Ok(Json(json!({ "trade": trade })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteBody {
    pub body_md: String,
}

/// `POST /api/journal/trades/:id/notes`.
pub async fn add_note(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
    Json(body): Json<NoteBody>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    if body.body_md.trim().is_empty() {
        return Err(bad("a note needs a body"));
    }
    if load(&state.pool, Some(user_id), &id).await?.is_none() {
        return Err(not_found());
    }
    let note_id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let ts = now_seconds();
    sqlx::query("INSERT INTO notes (id, trade_id, ts, body_md, user_id) VALUES (?, ?, ?, ?, ?)")
        .bind(&note_id)
        .bind(&id)
        .bind(ts)
        .bind(&body.body_md)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.resource_changed(crate::mcp_resources::trade_uri(&id));
    Ok(Json(
        json!({ "id": note_id, "ts": ts, "bodyMd": body.body_md }),
    ))
}

/// `DELETE /api/journal/notes/:id`.
pub async fn delete_note(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let trade_id: Option<String> =
        sqlx::query_scalar("SELECT trade_id FROM notes WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some(trade_id) = trade_id else {
        return Err(not_found());
    };
    sqlx::query("DELETE FROM notes WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.resource_changed(crate::mcp_resources::trade_uri(&trade_id));
    Ok(Json(json!({ "deleted": true })))
}

/// `POST /api/journal/trades`: a hand-written trade, `source=manual`.
pub async fn create_trade(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(mut body): Json<ManualTrade>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    body.user_id = Some(user_id);
    let id = journal(&state).add_manual(&body).await.map_err(bad)?;
    let trade = load(&state.pool, Some(user_id), &id)
        .await?
        .ok_or_else(not_found)?;
    state.resource_changed(crate::mcp_resources::trade_uri(&id));
    state.resource_list_changed();
    Ok((StatusCode::CREATED, Json(json!({ "trade": trade }))))
}

/// `DELETE /api/journal/trades/:id`: manual and imported trades only.
pub async fn delete_trade(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let source: Option<String> =
        sqlx::query_scalar("SELECT source FROM trades WHERE id = ? AND user_id = ?")
            .bind(&id)
            .bind(user_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some(source) = source else {
        return Err(not_found());
    };
    if source != "manual" && source != "import" {
        return Err(conflict("a broker trade cannot be deleted"));
    }
    sqlx::query("DELETE FROM trades WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.resource_changed(crate::mcp_resources::trade_uri(&id));
    state.resource_list_changed();
    Ok(Json(json!({ "deleted": true })))
}

/// `GET /api/journal/tags`.
pub async fn list_tags(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
) -> Result<Json<Vec<TagView>>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let rows = sqlx::query("SELECT id, name, color FROM tags WHERE user_id = ? ORDER BY name")
        .bind(user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|row| TagView {
                id: row.get(0),
                name: row.get(1),
                color: row.get(2),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagBody {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

/// `POST /api/journal/tags`: creates it or returns the one with that name.
pub async fn create_tag(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Json(body): Json<TagBody>,
) -> Result<(StatusCode, Json<TagView>), ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(bad("a tag needs a name"));
    }
    if name.chars().count() > 64 {
        return Err(bad("a tag name is at most 64 characters"));
    }
    let mut conn = state.pool.acquire().await.map_err(ApiError::internal)?;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *conn)
        .await
        .map_err(ApiError::internal)?;
    let outcome: Result<Option<(StatusCode, TagView)>, ApiError> = async {
        let existing: Option<TagView> =
            sqlx::query("SELECT id, name, color FROM tags WHERE name = ? AND user_id = ?")
                .bind(name)
                .bind(user_id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(ApiError::internal)?
                .map(|row| TagView {
                    id: row.get(0),
                    name: row.get(1),
                    color: row.get(2),
                });
        if let Some(tag) = existing {
            return Ok(Some((StatusCode::OK, tag)));
        }
        let id: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
            .fetch_one(&mut *conn)
            .await
            .map_err(ApiError::internal)?;
        sqlx::query("INSERT INTO tags (id, name, color, user_id) VALUES (?, ?, ?, ?)")
            .bind(&id)
            .bind(name)
            .bind(&body.color)
            .bind(user_id)
            .execute(&mut *conn)
            .await
            .map_err(ApiError::internal)?;
        Ok(Some((
            StatusCode::CREATED,
            TagView {
                id,
                name: name.to_owned(),
                color: body.color.clone(),
            },
        )))
    }
    .await;
    match outcome {
        Ok(Some((status, tag))) => {
            sqlx::query("COMMIT")
                .execute(&mut *conn)
                .await
                .map_err(ApiError::internal)?;
            Ok((status, Json(tag)))
        }
        Ok(None) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(bad("could not create the tag"))
        }
        Err(error) => {
            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
            Err(error)
        }
    }
}

/// `DELETE /api/journal/tags/:id`.
pub async fn delete_tag(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|Extension(info)| info)).await?;
    let deleted = sqlx::query("DELETE FROM tags WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .rows_affected();
    if deleted == 0 {
        return Err(not_found());
    }
    Ok(Json(json!({ "deleted": true })))
}

//! MCP server (docs/ROADMAP.md → 48.3).
//!
//! `POST /mcp` speaks the Model Context Protocol over Streamable HTTP:
//! JSON-RPC 2.0 in the body, a JSON-RPC reply out (no SSE stream is needed, so
//! none is opened). The specification was read at modelcontextprotocol.io on
//! 2026-12-10 and its current revision is **2026-07-28**: per-request `_meta`
//! carrying the protocol version, `server/discover` instead of a handshake and
//! no GET stream. Those requests are answered. The older `initialize` handshake
//! is answered too, pinned to `2025-06-18`, because every client in use today
//! still opens with it; `server/discover` advertises the modern revision.
//!
//! Hand-written dispatcher, not the official `rmcp` SDK: `rmcp` 3.13.0 pulls a
//! dependency tree of 83 crates on its own (schemars, uuid, pastey, base64,
//! tokio-util, rmcp-macros) and wants to own the axum service and its auth.
//! The thirteen tools here are thin wrappers over handlers that already exist,
//! so the JSON dispatcher below is smaller than the SDK glue would be.
//!
//! Auth is a bearer API token; the scope is checked per tool, not per route.
//! Every call writes one audit row carrying the token's label. Every payload is
//! capped at [`CAP_BYTES`] with a `truncated` flag, and there is no trading
//! tool: a stolen MCP token cannot place, modify or close anything.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Map, Value};

use crate::{
    api_tokens::{self, TokenRow},
    archive::{self, CandleQuery},
    audit,
    auth::ApiError,
    calendar, journal_api, market, stats, AppState,
};

/// The revision this implementation was written against.
pub const SPEC_REVISION: &str = "2026-07-28";
/// What `initialize` answers: the newest revision that still has a handshake.
pub const LEGACY_REVISION: &str = "2025-06-18";
/// Payload cap for one tool result; the biggest array is trimmed to fit.
pub const CAP_BYTES: usize = 32_000;
/// `candles_get` never returns more than this many rows.
pub const MAX_CANDLES: usize = 5_000;
/// Larger images come back as text instead of MCP image content.
pub const MAX_IMAGE_BYTES: usize = 1_048_576;

const SERVER_NAME: &str = "opencharts";

/// `POST /mcp`.
pub async fn handler(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let token = match api_tokens::bearer_token(&state.pool, &headers).await {
        Ok(Some(token)) => token,
        Ok(None) => return unauthorized(),
        Err(error) => {
            let (code, message, status) = error.parts();
            return (
                status,
                Json(json!({ "error": { "code": code, "message": message } })),
            )
                .into_response();
        }
    };

    let request: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(error) => {
            return rpc_response(
                json!(null),
                Err(rpc_error(-32700, error.to_string())),
                false,
            )
        }
    };
    if request.is_array() {
        return rpc_response(
            json!(null),
            Err(rpc_error(-32600, "batched requests are not supported")),
            false,
        );
    }
    let id = request.get("id").cloned();
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return rpc_response(
            id.unwrap_or(Value::Null),
            Err(rpc_error(-32600, "`method` is required")),
            false,
        );
    };
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    let modern = params
        .get("_meta")
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str)
        .is_some_and(|version| version == SPEC_REVISION);

    // A notification has no id and gets no body.
    let Some(id) = id else {
        return StatusCode::ACCEPTED.into_response();
    };

    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "server/discover" => Ok(discover()),
        "tools/list" => Ok(tools_list(&token)),
        "tools/call" => call_tool(&state, &token, &params).await,
        "ping" => Ok(json!({})),
        _ => Err(rpc_error(-32601, format!("unknown method {method:?}"))),
    };
    rpc_response(id, result, modern)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": {
                "code": "invalid_token",
                "message": "the API token is unknown or revoked"
            }
        })),
    )
        .into_response()
}

fn rpc_error(code: i64, message: impl Into<String>) -> Value {
    let message = message.into();
    json!({ "code": code, "message": message })
}

fn rpc_response(id: Value, result: Result<Value, Value>, modern: bool) -> Response {
    let body = match result {
        Ok(mut value) => {
            if modern {
                if let Some(object) = value.as_object_mut() {
                    object
                        .entry("resultType")
                        .or_insert_with(|| json!("complete"));
                }
            }
            json!({ "jsonrpc": "2.0", "id": id, "result": value })
        }
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn server_info() -> Value {
    json!({ "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") })
}

fn instructions() -> &'static str {
    "An FX trading terminal's own data: archived candles, session statistics, \
     the economic calendar, the paper journal, attachments and price alerts. \
     There are no trading tools. Every result is capped and carries `truncated`."
}

fn initialize(params: &Value) -> Value {
    json!({
        "protocolVersion": LEGACY_REVISION,
        "capabilities": { "tools": {} },
        "serverInfo": server_info(),
        "instructions": instructions(),
        "_meta": { "requestedVersion": params.get("protocolVersion").cloned().unwrap_or(Value::Null) },
    })
}

fn discover() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": [SPEC_REVISION],
        "capabilities": { "tools": {} },
        "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        "instructions": instructions(),
    })
}

/// A tool and the scope that may call it. The journal needs `journal` even for
/// reads: the MCP step refuses a `read` token there, which is stricter than the
/// HTTP middleware (where reading the journal is allowed with `read`).
struct Tool {
    name: &'static str,
    scope: &'static str,
    title: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

fn scope_allows(token: &TokenRow, scope: &str) -> bool {
    token.scopes.iter().any(|held| held == scope)
}

fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "stats_query",
            scope: "read",
            title: "Statistics query",
            description: "Session statistics over archive M1 bars: one metric, one unit, one grouping, aggregates. A bucket is one group on one local date for one symbol.",
            schema: stats_schema,
        },
        Tool {
            name: "candles_get",
            scope: "read",
            title: "Archived candles",
            description: "M1/M5/... candles for one symbol between two epoch seconds. At most 5000 rows; the newest are dropped and `truncated` is true.",
            schema: candles_schema,
        },
        Tool {
            name: "symbols_search",
            scope: "read",
            title: "Search symbols",
            description: "Tradable symbols across the configured venues, filtered by a substring of the id or name.",
            schema: symbols_schema,
        },
        Tool {
            name: "sessions_list",
            scope: "read",
            title: "Trading sessions",
            description: "The configured sessions (id, label, local opening and closing time, timezone).",
            schema: empty_schema,
        },
        Tool {
            name: "archive_status",
            scope: "read",
            title: "Archive status",
            description: "Stored M1 coverage per tracked symbol, plus the database size.",
            schema: empty_schema,
        },
        Tool {
            name: "journal_search",
            scope: "journal",
            title: "Search the journal",
            description: "Journal trades by symbol, tag, setup, side, result, source, account or time range.",
            schema: journal_search_schema,
        },
        Tool {
            name: "journal_get",
            scope: "journal",
            title: "Read one trade",
            description: "One journal trade with its fills, notes, tags and attachment list.",
            schema: id_schema,
        },
        // ponytail: a `journal` token reads every account's trades, so an
        // `accounts` filter is not checked against `lab_owner`. Per-token
        // ownership of the journal belongs in `journal_api::where_of` (one
        // place, every reader); do it when a token is handed to someone who
        // should not see the owner's whole journal.
        Tool {
            name: "journal_stats",
            scope: "journal",
            title: "Journal statistics",
            description: "Win rate, net and expectancy, optionally grouped by tag, session, weekday, hour, symbol, setup, account or month.",
            schema: journal_search_schema,
        },
        Tool {
            name: "attachment_get",
            scope: "journal",
            title: "Fetch an attachment",
            description: "One journal attachment as MCP image content. Larger than 1 MiB comes back as text.",
            schema: id_schema,
        },
        Tool {
            name: "calendar_events",
            scope: "read",
            title: "Economic calendar",
            description: "Calendar events between two epoch seconds, filtered by currency and impact. At most 31 days per call.",
            schema: calendar_schema,
        },
        Tool {
            name: "alerts_list",
            scope: "read",
            title: "Armed alerts",
            description: "Placed drawings that have an alert enabled, across symbols or one symbol.",
            schema: alerts_list_schema,
        },
        Tool {
            name: "alerts_create",
            scope: "journal",
            title: "Create an alert",
            description: "Add a horizontal price line with an alert to a symbol's drawings. The server watches it with every tab closed.",
            schema: alerts_create_schema,
        },
        Tool {
            name: "alerts_delete",
            scope: "journal",
            title: "Delete an alert",
            description: "Remove one drawing (and its alert) from a symbol.",
            schema: alerts_delete_schema,
        },
        Tool {
            name: "lab_create",
            scope: "trade",
            title: "Create a lab account",
            description: "Create a paper lab account owned by this token (52.6). The quota of active accounts per token applies.",
            schema: lab_create_schema,
        },
        Tool {
            name: "lab_list",
            scope: "journal",
            title: "List this token's lab accounts",
            description: "Every paper account this token owns, with balance, equity, open positions and drawdown.",
            schema: empty_schema,
        },
        Tool {
            name: "lab_get",
            scope: "journal",
            title: "One lab account",
            description: "One account this token owns: settings, balance, open positions, the equity curve and drawdown.",
            schema: lab_id_schema,
        },
        Tool {
            name: "lab_stats",
            scope: "journal",
            title: "Lab account statistics",
            description: "The journal statistics of one account this token owns: win rate, expectancy, profit factor, net, drawdown.",
            schema: lab_id_schema,
        },
        Tool {
            name: "lab_equity",
            scope: "journal",
            title: "Lab equity record",
            description: "The equity curve of one account this token owns, oldest first.",
            schema: lab_id_schema,
        },
        Tool {
            name: "lab_finish",
            scope: "trade",
            title: "Finish a lab account",
            description: "Finish one account this token owns with a closing note. It becomes read-only and its report is kept.",
            schema: lab_finish_schema,
        },
        Tool {
            name: "lab_clone",
            scope: "trade",
            title: "Clone a lab account",
            description: "Create a new account this token owns from the settings of one it owns; history is not copied.",
            schema: lab_clone_schema,
        },
    ]
}

fn lab_create_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "label": { "type": "string" },
            "startingBalance": { "type": "number" },
            "description": { "type": "string" },
            "goal": { "type": "string" },
            "hypothesis": { "type": "string" },
            "leverage": { "type": "number" },
            "accounting": { "type": "string", "enum": ["hedging", "netting"] },
            "currency": { "type": "string" },
            "costModel": { "type": "object" },
            "limits": { "type": "object" },
        },
        "required": ["label", "startingBalance"],
        "additionalProperties": false,
    })
}

fn lab_finish_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string" }, "note": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

fn lab_clone_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string" }, "goal": { "type": "boolean" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

fn tools_list(token: &TokenRow) -> Value {
    let listed = tools()
        .into_iter()
        .filter(|tool| scope_allows(token, tool.scope))
        .map(|tool| {
            json!({
                "name": tool.name,
                "title": tool.title,
                "description": tool.description,
                "inputSchema": (tool.schema)(),
            })
        })
        .collect::<Vec<_>>();
    json!({ "tools": listed })
}

async fn call_tool(state: &AppState, token: &TokenRow, params: &Value) -> Result<Value, Value> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(rpc_error(-32602, "`params.name` is required".to_owned()));
    };
    let Some(tool) = tools().into_iter().find(|tool| tool.name == name) else {
        return Err(rpc_error(-32602, format!("unknown tool {name:?}")));
    };
    if !scope_allows(token, tool.scope) {
        return Err(json!({
            "code": -32001,
            "message": format!("the token does not carry the {:?} scope", tool.scope),
            "data": { "scope": tool.scope },
        }));
    }
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let outcome = execute(state, token, name, &args).await;
    let result = match outcome {
        Ok(reply) => reply,
        Err(error) => {
            let (code, message, _) = error.parts();
            let text = json!({ "error": { "code": code, "message": message } }).to_string();
            json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
        }
    };

    let ok = result.get("isError") != Some(&json!(true));
    if let Err(error) = audit::record(
        &state.pool,
        &format!("token:{}", token.label),
        "mcp.call",
        None,
        json!({ "tool": name, "arguments": args }),
        if ok { "ok" } else { "error" },
    )
    .await
    {
        tracing::warn!("audit write failed for mcp.call: {error}");
    }
    Ok(result)
}

/// One tool result, as content blocks.
enum Reply {
    Data(Value),
    Image {
        base64: String,
        mime: String,
        caption: Value,
    },
}

impl Reply {
    fn into_value(self) -> Value {
        match self {
            Reply::Data(value) => {
                let value = capped(value);
                json!({
                    "isError": false,
                    "content": [{ "type": "text", "text": value.to_string() }],
                })
            }
            Reply::Image {
                base64,
                mime,
                caption,
            } => json!({
                "isError": false,
                "content": [
                    { "type": "image", "data": base64, "mimeType": mime },
                    { "type": "text", "text": capped(caption).to_string() },
                ],
            }),
        }
    }
}

async fn execute(
    state: &AppState,
    token: &TokenRow,
    name: &str,
    args: &Value,
) -> Result<Value, ApiError> {
    let reply = match name {
        "stats_query" => stats_query(state, args).await?,
        "candles_get" => candles_get(state, args).await?,
        "symbols_search" => symbols_search(state, args).await?,
        "sessions_list" => sessions_list(state).await?,
        "archive_status" => archive_status(state).await?,
        "journal_search" => journal_search(state, args).await?,
        "journal_get" => journal_get(state, args).await?,
        "journal_stats" => journal_stats(state, args).await?,
        "attachment_get" => attachment_get(state, args).await?,
        "calendar_events" => calendar_events(state, args).await?,
        "alerts_list" => alerts_list(state, args).await?,
        "alerts_create" => alerts_create(state, args).await?,
        "alerts_delete" => alerts_delete(state, args).await?,
        "lab_create" => lab_create(state, token, args).await?,
        "lab_list" => lab_list(state, token).await?,
        "lab_get" => lab_get(state, token, args).await?,
        "lab_stats" => lab_stats(state, token, args).await?,
        "lab_equity" => lab_equity(state, token, args).await?,
        "lab_finish" => lab_finish(state, token, args).await?,
        "lab_clone" => lab_clone(state, token, args).await?,
        _ => return Err(bad("unknown tool")),
    };
    Ok(reply.into_value())
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| bad(format!("`{key}` is required")))
}

fn epoch(args: &Value, key: &str) -> Result<i64, ApiError> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| bad(format!("`{key}` is required, in epoch seconds")))
}

/// Keep the biggest top-level array under the cap by dropping its tail.
fn capped(mut value: Value) -> Value {
    let mut truncated = value
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    for _ in 0..64 {
        if value.to_string().len() <= CAP_BYTES {
            break;
        }
        let Some((key, len)) = value.as_object().and_then(|object| {
            object
                .iter()
                .filter_map(|(key, item)| item.as_array().map(|array| (key.clone(), array.len())))
                .max_by_key(|(_, len)| *len)
        }) else {
            break;
        };
        let keep = len * 3 / 4;
        if let Some(array) = value.get_mut(&key).and_then(Value::as_array_mut) {
            array.truncate(keep);
        }
        truncated = true;
        if keep == 0 {
            break;
        }
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("truncated".to_owned(), json!(truncated));
    }
    value
}

async fn stats_query(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let body: stats::QueryBody =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    let report = stats::run(state, body).await?;
    let value = serde_json::to_value(report).map_err(ApiError::internal)?;
    Ok(Reply::Data(value))
}

async fn candles_get(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let query = CandleQuery {
        symbol: required(args, "symbol")?.to_owned(),
        from: epoch(args, "from")?,
        to: epoch(args, "to")?,
        tf: args
            .get("tf")
            .and_then(Value::as_str)
            .unwrap_or("M1")
            .to_owned(),
    };
    let Json(mut bars) = archive::candles(State(state.clone()), Query(query)).await?;
    let truncated = bars.len() > MAX_CANDLES;
    bars.truncate(MAX_CANDLES);
    let rows = serde_json::to_value(&bars).map_err(ApiError::internal)?;
    Ok(Reply::Data(json!({ "rows": rows, "truncated": truncated })))
}

async fn symbols_search(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let needle = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let (_, Json(symbols)) = market::symbols(State(state.clone())).await?;
    let mut rows: Vec<Value> = symbols
        .into_iter()
        .filter(|symbol| {
            needle.is_empty()
                || symbol.id.to_ascii_lowercase().contains(&needle)
                || symbol.name.to_ascii_lowercase().contains(&needle)
                || symbol
                    .display_name
                    .as_deref()
                    .is_some_and(|name| name.to_ascii_lowercase().contains(&needle))
        })
        .map(|symbol| {
            json!({
                "id": symbol.id,
                "name": symbol.name,
                "displayName": symbol.display_name,
                "category": symbol.category,
                "tickSize": symbol.tick_size,
            })
        })
        .collect();
    rows.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    Ok(Reply::Data(
        json!({ "symbols": rows, "truncated": truncated }),
    ))
}

async fn sessions_list(state: &AppState) -> Result<Reply, ApiError> {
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
    Ok(Reply::Data(json!({ "sessions": rows, "truncated": false })))
}

async fn archive_status(state: &AppState) -> Result<Reply, ApiError> {
    let Json(status) = archive::status(State(state.clone())).await?;
    let value = serde_json::to_value(status).map_err(ApiError::internal)?;
    Ok(Reply::Data(value))
}

async fn journal_search(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let query: journal_api::TradeQuery =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    let Json(value) = journal_api::list_trades(State(state.clone()), Query(query)).await?;
    Ok(Reply::Data(value))
}

async fn journal_get(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    let Json(trade) = journal_api::get_trade(State(state.clone()), Path(id.to_owned())).await?;
    let value = serde_json::to_value(trade).map_err(ApiError::internal)?;
    Ok(Reply::Data(value))
}

async fn journal_stats(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let query: journal_api::TradeQuery =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    let Json(value) = journal_api::stats(State(state.clone()), Query(query)).await?;
    Ok(Reply::Data(value))
}

async fn attachment_get(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT path, mime FROM attachments WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((relative, mime)) = row else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such attachment",
        ));
    };
    if relative.contains("..") {
        return Err(bad("attachment path is not safe"));
    }
    let bytes = std::fs::read(state.data_dir().join(&relative)).map_err(|error| {
        tracing::error!(%error, path = %relative, "attachment file");
        ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "the attachment file is missing",
        )
    })?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Ok(Reply::Data(json!({
            "id": id,
            "mime": mime,
            "bytes": bytes.len(),
            "truncated": true,
            "note": "larger than 1 MiB; fetched as metadata only",
        })));
    }
    Ok(Reply::Image {
        base64: base64(&bytes),
        mime: mime.clone(),
        caption: json!({ "id": id, "mime": mime, "bytes": bytes.len(), "truncated": false }),
    })
}

async fn calendar_events(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let list = |key: &str| -> Option<String> {
        args.get(key).and_then(Value::as_array).map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(",")
        })
    };
    let query = calendar::ListQuery {
        from: epoch(args, "from")?,
        to: epoch(args, "to")?,
        currencies: list("currencies"),
        impact: list("impact"),
    };
    let Json(mut value) = calendar::list(State(state.clone()), None, Query(query)).await?;
    Ok(Reply::Data({
        if let Some(object) = value.as_object_mut() {
            object.insert("truncated".to_owned(), json!(false));
        }
        value
    }))
}

const DRAWINGS: &str = "oc_drawings_";

async fn alerts_list(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let symbol = args.get("symbol").and_then(Value::as_str);
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM kv WHERE key LIKE ? AND deleted = 0 ORDER BY key")
            .bind(format!("{DRAWINGS}%"))
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let mut alerts = Vec::new();
    for (key, value) in rows {
        let Some(id) = key.strip_prefix(DRAWINGS) else {
            continue;
        };
        if symbol.is_some_and(|wanted| wanted != id) {
            continue;
        }
        let Ok(items) = serde_json::from_str::<Vec<Value>>(&value) else {
            continue;
        };
        for item in items {
            if item.get("alertEnabled") != Some(&json!(true)) {
                continue;
            }
            alerts.push(json!({
                "symbol": id,
                "id": item.get("id"),
                "price": item.get("price"),
                "price2": item.get("price2"),
                "message": item.get("alertMessage"),
            }));
        }
    }
    let truncated = alerts.len() > 200;
    alerts.truncate(200);
    Ok(Reply::Data(
        json!({ "alerts": alerts, "truncated": truncated }),
    ))
}

async fn drawings_of(state: &AppState, symbol: &str) -> Result<Vec<Value>, ApiError> {
    let value = crate::kv::get_value(&state.pool, &format!("{DRAWINGS}{symbol}"))
        .await
        .map_err(ApiError::internal)?;
    Ok(value
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default())
}

async fn write_drawings(state: &AppState, symbol: &str, rows: &[Value]) -> Result<(), ApiError> {
    let key = format!("{DRAWINGS}{symbol}");
    let value = serde_json::to_string(rows).map_err(ApiError::internal)?;
    let now = crate::now_seconds();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let current: Option<(i64,)> = sqlx::query_as("SELECT rev FROM kv WHERE key = ?")
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    let rev = match current {
        Some((rev,)) => {
            sqlx::query(
                "UPDATE kv SET value = ?, rev = ?, updated_at = ?, deleted = 0 WHERE key = ?",
            )
            .bind(&value)
            .bind(rev + 1)
            .bind(now)
            .bind(&key)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
            rev + 1
        }
        None => {
            sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, ?)")
                .bind(&key)
                .bind(&value)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(ApiError::internal)?;
            1
        }
    };
    tx.commit().await.map_err(ApiError::internal)?;
    state.announce(crate::ServerEvent::Kv {
        key: key.clone(),
        rev,
    });
    Ok(())
}

async fn alerts_create(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let symbol = required(args, "symbol")?.to_owned();
    let price = args
        .get("price")
        .and_then(Value::as_f64)
        .ok_or_else(|| bad("`price` is required"))?;
    let mut rows = drawings_of(state, &symbol).await?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let id = format!("mcp-{nanos:x}");
    rows.push(json!({
        "id": id,
        "type": args.get("kind").and_then(Value::as_str).unwrap_or("horizontal"),
        "price": price,
        "price2": args.get("price2").and_then(Value::as_f64),
        "time": null,
        "time2": null,
        "alertEnabled": true,
        "alertMessage": args.get("message").and_then(Value::as_str),
    }));
    write_drawings(state, &symbol, &rows).await?;
    Ok(Reply::Data(
        json!({ "created": true, "symbol": symbol, "id": id, "truncated": false }),
    ))
}

async fn alerts_delete(state: &AppState, args: &Value) -> Result<Reply, ApiError> {
    let symbol = required(args, "symbol")?.to_owned();
    let id = required(args, "id")?;
    let mut rows = drawings_of(state, &symbol).await?;
    let before = rows.len();
    rows.retain(|row| row.get("id").and_then(Value::as_str) != Some(id));
    let deleted = rows.len() != before;
    if deleted {
        write_drawings(state, &symbol, &rows).await?;
    }
    Ok(Reply::Data(
        json!({ "deleted": deleted, "symbol": symbol, "id": id, "truncated": false }),
    ))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(ALPHABET[(((first & 0b0000_0011) << 4) | (second >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(((second & 0b0000_1111) << 2) | (third >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(third & 0b0011_1111) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn object(properties: Value, required: Value) -> Value {
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), properties);
    if required != json!([]) {
        schema.insert("required".into(), required);
    }
    Value::Object(schema)
}

fn empty_schema() -> Value {
    object(json!({}), json!([]))
}

fn id_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "Trade or attachment id" } }),
        json!(["id"]),
    )
}

/// The lab tools take an account id, not a trade id.
fn lab_id_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "Lab account id" } }),
        json!(["id"]),
    )
}

fn stats_schema() -> Value {
    object(
        json!({
            "symbols": { "type": "array", "items": { "type": "string" }, "description": "Archive ids, e.g. EURUSD or binance:BTCUSDT" },
            "from": { "type": "string", "description": "First local date, YYYY-MM-DD" },
            "to": { "type": "string", "description": "End date, exclusive, YYYY-MM-DD" },
            "timezone": { "type": "string", "description": "IANA zone, e.g. Europe/London" },
            "filters": {
                "type": "object",
                "properties": {
                    "weekdays": { "type": "array", "items": { "type": "string", "enum": ["mon","tue","wed","thu","fri","sat","sun"] } },
                    "session": { "type": "string", "description": "Session id, needed by group_by session_hour" },
                    "hours": {
                        "type": "object",
                        "properties": { "from": { "type": "integer" }, "to": { "type": "integer" } },
                        "description": "Half-open hour range: session hours when a session is set, else clock hours"
                    },
                    "exclude_days": { "type": "array", "items": { "type": "string" }, "description": "YYYY-MM-DD dates to skip, e.g. high-impact event days" }
                }
            },
            "metric": { "type": "string", "enum": ["range","true_range","open_to_close","high_from_open","low_from_open","abs_return","volume"] },
            "unit": { "type": "string", "enum": ["price","ticks","pips","percent"] },
            "group_by": { "type": "string", "enum": ["session_hour","clock_hour","weekday","month","day","symbol"] },
            "aggregates": { "type": "array", "items": { "type": "string", "enum": ["count","min","max","mean","median","p10","p25","p75","p90","stddev"] } },
            "with_days": { "type": "boolean", "description": "Add the dates behind min and max" }
        }),
        json!(["symbols", "from", "to"]),
    )
}

fn candles_schema() -> Value {
    object(
        json!({
            "symbol": { "type": "string", "description": "Archive id, e.g. EURUSD" },
            "from": { "type": "integer", "description": "Epoch seconds, inclusive" },
            "to": { "type": "integer", "description": "Epoch seconds, exclusive; at most 31 days" },
            "tf": { "type": "string", "enum": ["M1","M5","M15","M30","H1","H4","D1"], "description": "Default M1" }
        }),
        json!(["symbol", "from", "to"]),
    )
}

fn symbols_schema() -> Value {
    object(
        json!({
            "query": { "type": "string", "description": "Case-insensitive substring of the id, name or display name" },
            "limit": { "type": "integer", "description": "Default 50, at most 200" }
        }),
        json!([]),
    )
}

fn journal_search_schema() -> Value {
    object(
        json!({
            "symbol": { "type": "string" },
            "tag": { "type": "string" },
            "setup": { "type": "string" },
            "side": { "type": "string", "enum": ["buy","sell"] },
            "result": { "type": "string", "enum": ["win","loss","be"] },
            "source": { "type": "string", "enum": ["broker","manual","import","backtest"] },
            "accounts": { "type": "string", "description": "Comma-separated account ids" },
            "group": { "type": "string", "description": "A tree group id" },
            "starred": { "type": "boolean" },
            "from": { "type": "integer", "description": "Epoch seconds, inclusive" },
            "to": { "type": "integer", "description": "Epoch seconds, exclusive" },
            "limit": { "type": "integer", "description": "Default 50, at most 500" },
            "offset": { "type": "integer" },
            "groupBy": { "type": "string", "enum": ["tag","session","weekday","hour","symbol","setup","account","month"], "description": "journal_stats only" }
        }),
        json!([]),
    )
}

fn calendar_schema() -> Value {
    object(
        json!({
            "from": { "type": "integer", "description": "Epoch seconds, inclusive" },
            "to": { "type": "integer", "description": "Epoch seconds, exclusive; at most 31 days" },
            "currencies": { "type": "array", "items": { "type": "string" }, "description": "e.g. [\"USD\"]" },
            "impact": { "type": "array", "items": { "type": "string" }, "description": "e.g. [\"high\"]" }
        }),
        json!(["from", "to"]),
    )
}

fn alerts_list_schema() -> Value {
    object(
        json!({ "symbol": { "type": "string", "description": "Optional; every symbol when absent" } }),
        json!([]),
    )
}

fn alerts_create_schema() -> Value {
    object(
        json!({
            "symbol": { "type": "string", "description": "Terminal id, e.g. EURUSD" },
            "price": { "type": "number", "description": "The line's price" },
            "message": { "type": "string", "description": "Message delivered with the alert" },
            "kind": { "type": "string", "enum": ["horizontal"], "description": "Default horizontal" }
        }),
        json!(["symbol", "price"]),
    )
}

fn alerts_delete_schema() -> Value {
    object(
        json!({
            "symbol": { "type": "string" },
            "id": { "type": "string", "description": "Drawing id from alerts_list" }
        }),
        json!(["symbol", "id"]),
    )
}

/// 52.6: a lab account is only visible to the token that created it. An
/// unknown id and another token's id answer the same 404, so existence is not
/// leaked.
async fn lab_owned(state: &AppState, token: &TokenRow, id: &str) -> Result<(), ApiError> {
    let owner: Option<String> = sqlx::query_scalar("SELECT lab_owner FROM accounts WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .flatten();
    if owner.as_deref() == Some(token.id.as_str()) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "no such lab account",
    ))
}

async fn lab_quota(state: &AppState, token: &TokenRow) -> Result<(), ApiError> {
    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM accounts WHERE lab_owner = ? AND status != 'finished'",
    )
    .bind(&token.id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if active >= token.max_lab_accounts {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "lab_quota",
            format!(
                "{} active lab account(s) is this token's quota; finish one first",
                token.max_lab_accounts
            ),
        ));
    }
    Ok(())
}

/// 52.6: the pre-check runs before the insert, so two concurrent creates can
/// both see room. The row is written with its owner already set (no window);
/// this second count is what a race cannot pass, and the loser is removed
/// before it is ever returned. A spurious refusal under a race is acceptable:
/// the caller retries and the quota held.
async fn settle_quota(state: &AppState, token: &TokenRow, id: &str) -> Result<(), ApiError> {
    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM accounts WHERE lab_owner = ? AND status != 'finished'",
    )
    .bind(&token.id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if active <= token.max_lab_accounts {
        return Ok(());
    }
    sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.paper().forget(id).await;
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "lab_quota",
        format!(
            "{} active lab account(s) is this token's quota; finish one first",
            token.max_lab_accounts
        ),
    ))
}

async fn lab_create(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    lab_quota(state, token).await?;
    let label = required(args, "label")?;
    let starting_balance = args
        .get("startingBalance")
        .and_then(Value::as_f64)
        .ok_or_else(|| bad("`startingBalance` is required"))?;
    let body = crate::accounts::CreateBody {
        label: label.to_owned(),
        platform: "paper".to_owned(),
        mode: "demo".to_owned(),
        group_name: String::new(),
        tags: Vec::new(),
        policy_note: String::new(),
        credential: None,
        trading_enabled: true,
        confirm_live: false,
        starting_balance: Some(starting_balance),
        currency: args
            .get("currency")
            .and_then(Value::as_str)
            .map(str::to_owned),
        accounting: args
            .get("accounting")
            .and_then(Value::as_str)
            .map(str::to_owned),
        description: args
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        goal: args
            .get("goal")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        hypothesis: args
            .get("hypothesis")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        leverage: args.get("leverage").and_then(Value::as_f64).unwrap_or(0.0),
        cost_model: args
            .get("costModel")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| bad(error.to_string()))?,
        limits: args
            .get("limits")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| bad(error.to_string()))?,
        kind: Some("agent".to_owned()),
        status: Some("active".to_owned()),
        lab_owner: Some(token.id.clone()),
    };
    let Json(created) = crate::accounts::create(State(state.clone()), None, Json(body)).await?;
    settle_quota(state, token, &created.id).await?;
    Ok(Reply::Data(
        serde_json::to_value(created).map_err(ApiError::internal)?,
    ))
}

async fn lab_list(state: &AppState, token: &TokenRow) -> Result<Reply, ApiError> {
    let Json(rows) = crate::lab_api::list(State(state.clone())).await?;
    let owned: Vec<String> = sqlx::query_scalar("SELECT id FROM accounts WHERE lab_owner = ?")
        .bind(&token.id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|row| owned.contains(&row.account.id))
        .collect();
    Ok(Reply::Data(
        serde_json::to_value(rows).map_err(ApiError::internal)?,
    ))
}

async fn lab_get(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let Json(page) = crate::lab_api::get(State(state.clone()), Path(id.to_owned())).await?;
    Ok(Reply::Data(page))
}

async fn lab_stats(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let query = crate::journal_api::TradeQuery {
        accounts: Some(id.to_owned()),
        ..Default::default()
    };
    let Json(stats) = crate::journal_api::stats(State(state.clone()), Query(query)).await?;
    Ok(Reply::Data(stats))
}

async fn lab_equity(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let Json(page) = crate::lab_api::get(State(state.clone()), Path(id.to_owned())).await?;
    Ok(Reply::Data(
        json!({ "curve": page.get("curve").cloned().unwrap_or_default() }),
    ))
}

async fn lab_finish(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let body = crate::lab_api::FinishBody {
        note: args
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    };
    let Json(account) =
        crate::lab_api::finish(State(state.clone()), None, Path(id.to_owned()), Json(body)).await?;
    Ok(Reply::Data(
        serde_json::to_value(account).map_err(ApiError::internal)?,
    ))
}

async fn lab_clone(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    lab_quota(state, token).await?;
    let body = crate::lab_api::CloneBody {
        goal: args.get("goal").and_then(Value::as_bool).unwrap_or(false),
        lab_owner: Some(token.id.clone()),
    };
    let Json(account) =
        crate::lab_api::clone(State(state.clone()), None, Path(id.to_owned()), Json(body)).await?;
    settle_quota(state, token, &account.id).await?;
    Ok(Reply::Data(
        serde_json::to_value(account).map_err(ApiError::internal)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_cap_trims_the_biggest_array_and_says_so() {
        let rows: Vec<Value> = (0..10_000)
            .map(|index| json!({ "i": index, "text": "abcdefghij" }))
            .collect();
        let value = capped(json!({ "rows": rows }));
        assert_eq!(value["truncated"], true);
        assert!(value.to_string().len() <= CAP_BYTES);
        assert!(!value["rows"].as_array().unwrap().is_empty());
    }

    #[test]
    fn a_small_payload_is_untouched_and_not_truncated() {
        let value = capped(json!({ "rows": [1, 2, 3] }));
        assert_eq!(value["truncated"], false);
        assert_eq!(value["rows"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn every_tool_has_a_schema_and_a_scope() {
        let tools = tools();
        // 52.6 added the seven lab tools to the original thirteen.
        assert_eq!(tools.len(), 20);
        for tool in &tools {
            let schema = (tool.schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert!(schema["properties"].is_object(), "{}", tool.name);
            assert!(!tool.description.is_empty(), "{}", tool.name);
        }
        assert_eq!(SPEC_REVISION, "2026-07-28");
    }
}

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
//! The tools are rows in `capabilities.rs` and thin wrappers over handlers that
//! already exist, so the JSON dispatcher below is smaller than the SDK glue
//! would be. `tools/list` is generated from the registry, annotations and all.
//!
//! Auth is a bearer API token; the scope is checked per tool, not per route.
//! Every call writes one audit row carrying the token's label. Every payload is
//! capped at [`CAP_BYTES`] with a `truncated` flag. Trading tools exist since
//! 51.6, but only behind a per-account mode the owner sets, off by default:
//! a stolen token with mode `none` drafts nothing and places nothing.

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
    calendar,
    capabilities::{self, Capability, Effect},
    journal_api, market, stats, AppState,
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

    // 51.5: the quota covers every method but `ping`; `tools/call` is admitted
    // inside `call_tool` so its refusal keeps the tool-result shape.
    if !matches!(method, "ping" | "tools/call") {
        if let Err(error) = crate::agents::admit(&state, &token).await {
            let error_value = crate::agents::refuse_rpc(&state, &token, method, &error).await;
            return rpc_response(id, Err(error_value), modern);
        }
    }

    let result = match method {
        "initialize" => Ok(initialize(&params)),
        "server/discover" => Ok(discover()),
        "tools/list" => tools_list(&state, &token).await,
        "tools/call" => call_tool(&state, &token, &params).await,
        "resources/list" => crate::mcp_resources::list(&state, &token).await,
        "resources/templates/list" => Ok(crate::mcp_resources::templates(&token)),
        "resources/read" => crate::mcp_resources::read(&state, &token, &params).await,
        "resources/subscribe" => crate::mcp_resources::subscribe(&state, &token, &params).await,
        "resources/unsubscribe" => crate::mcp_resources::unsubscribe(&state, &token, &params),
        "prompts/list" => Ok(crate::mcp_prompts::list(&token)),
        "prompts/get" => crate::mcp_prompts::get(&token, &params),
        "ping" => Ok(json!({})),
        _ => Err(rpc_error(-32601, format!("unknown method {method:?}"))),
    };
    rpc_response(id, result, modern)
}

pub(crate) fn unauthorized() -> Response {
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
     Order tools exist only where the owner gave this agent a mode on an \
     account (`propose` writes a draft, `auto` places); with no mode they \
     refuse. Resources are readable too (trades, accounts, sessions, the \
     strategy rules), and a subscribed client is told when one changes. \
     Prompts are ready workflows over the same tools. Every result is capped \
     and carries `truncated`."
}

fn initialize(params: &Value) -> Value {
    json!({
        "protocolVersion": LEGACY_REVISION,
        "capabilities": {
            "tools": {},
            "resources": { "subscribe": true, "listChanged": true },
            "prompts": {}
        },
        "serverInfo": server_info(),
        "instructions": instructions(),
        "_meta": { "requestedVersion": params.get("protocolVersion").cloned().unwrap_or(Value::Null) },
    })
}

fn discover() -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": [SPEC_REVISION],
        "capabilities": {
            "tools": {},
            "resources": { "subscribe": true, "listChanged": true },
            "prompts": {}
        },
        "_meta": { "io.modelcontextprotocol/serverInfo": server_info() },
        "instructions": instructions(),
    })
}

pub(crate) fn lab_create_schema() -> Value {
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

pub(crate) fn lab_finish_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string" }, "note": { "type": "string" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

pub(crate) fn lab_clone_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "id": { "type": "string" }, "goal": { "type": "boolean" } },
        "required": ["id"],
        "additionalProperties": false,
    })
}

pub(crate) fn scope_allows(token: &TokenRow, scope: &str) -> bool {
    token.scopes.iter().any(|held| held == scope)
}

/// One capability as `tools/list` shows it, annotations derived from `effect`
/// and `idempotent` (docs/ROADMAP.md → 51.1).
fn listed(capability: &Capability) -> Value {
    json!({
        "name": capability.name,
        "title": capability.title,
        "description": capability.summary,
        "inputSchema": (capability.input_schema)(),
        // No `outputSchema`: replies are content blocks, and MCP requires
        // `structuredContent` whenever a schema is advertised. The row still
        // carries one for the OpenAPI table (`x-ocd-tools`).
        "annotations": {
            "title": capability.title,
            "readOnlyHint": capability.effect == Effect::ReadOnly,
            "destructiveHint": capability.destructive,
            "idempotentHint": capability.idempotent,
            "openWorldHint": false,
        },
    })
}

async fn tools_list(state: &AppState, token: &TokenRow) -> Result<Value, Value> {
    // 51.6: `order_confirm`/`order_execute` are offered only where the agent
    // has a mode that can use them; the call itself checks the account's row.
    let modes: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT mode FROM agent_modes WHERE token_id = ?")
            .bind(&token.id)
            .fetch_all(state.reader())
            .await
            .map_err(|error| {
                let error = ApiError::internal(error);
                let (code, message, _) = error.parts();
                rpc_error(-32603, format!("{code}: {message}"))
            })?;
    let any = modes.iter().any(|mode| mode != "none");
    let auto = modes.iter().any(|mode| mode == "auto");
    let listed = capabilities::all()
        .iter()
        .filter(|capability| scope_allows(token, capability.scope))
        .filter(|capability| match capability.name {
            "order_propose" | "order_cancel_draft" => any,
            "order_confirm" => auto,
            "order_execute" => auto,
            _ => true,
        })
        .map(listed)
        .collect::<Vec<_>>();
    Ok(json!({ "tools": listed }))
}

/// Validate tool arguments against the JSON Schema advertised by `tools/list`.
/// The schemas are the small subset used in `capabilities.rs`; null is treated
/// as an omitted optional value so existing callers that send null still work.
fn validate_schema(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    if let Some(kind) = schema.get("type").and_then(Value::as_str) {
        match kind {
            "object" => {
                let Some(object) = value.as_object() else {
                    return Err(format!("`{path}` must be an object"));
                };
                if let Some(required) = schema.get("required").and_then(Value::as_array) {
                    for key in required.iter().filter_map(Value::as_str) {
                        if !object.contains_key(key) {
                            return Err(format!("`{key}` is required"));
                        }
                    }
                }
                if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                    for (key, property) in properties {
                        if let Some(item) = object.get(key) {
                            if !item.is_null() {
                                validate_schema(property, item, key)?;
                            }
                        }
                    }
                    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                        for key in object.keys() {
                            if !properties.contains_key(key) {
                                return Err(format!("unknown argument `{key}`"));
                            }
                        }
                    }
                } else if schema.get("additionalProperties") == Some(&Value::Bool(false))
                    && !object.is_empty()
                {
                    return Err(format!("`{path}` takes no arguments"));
                }
            }
            "array" => {
                let Some(array) = value.as_array() else {
                    return Err(format!("`{path}` must be an array"));
                };
                if let Some(min) = schema.get("minItems").and_then(Value::as_u64) {
                    if (array.len() as u64) < min {
                        return Err(format!("`{path}` needs at least {min} items"));
                    }
                }
                if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
                    if (array.len() as u64) > max {
                        return Err(format!("`{path}` allows at most {max} items"));
                    }
                }
                if let Some(items) = schema.get("items") {
                    for item in array {
                        if !item.is_null() {
                            validate_schema(items, item, path)?;
                        }
                    }
                }
            }
            "string" => {
                let Some(text) = value.as_str() else {
                    return Err(format!("`{path}` must be a string"));
                };
                if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                    if (text.chars().count() as u64) < min {
                        return Err(format!("`{path}` is too short"));
                    }
                }
                if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                    if (text.chars().count() as u64) > max {
                        return Err(format!("`{path}` is too long"));
                    }
                }
            }
            "number" => {
                if !value.is_number() {
                    return Err(format!("`{path}` must be a number"));
                }
            }
            "integer" => {
                if !(value.is_i64() || value.is_u64()) {
                    return Err(format!("`{path}` must be an integer"));
                }
            }
            "boolean" => {
                if !value.is_boolean() {
                    return Err(format!("`{path}` must be a boolean"));
                }
            }
            "null" => {}
            _ => {}
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            let allowed = options
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!("unknown {path} {value}; expected one of {allowed}"));
        }
    }
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        if !options
            .iter()
            .any(|option| validate_schema(option, value, path).is_ok())
        {
            return Err(format!("`{path}` does not match any allowed shape"));
        }
    }
    if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
        let matches = options
            .iter()
            .filter(|option| validate_schema(option, value, path).is_ok())
            .count();
        if matches != 1 {
            return Err(format!("`{path}` must match exactly one allowed shape"));
        }
    }
    Ok(())
}

async fn call_tool(state: &AppState, token: &TokenRow, params: &Value) -> Result<Value, Value> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(rpc_error(-32602, "`params.name` is required".to_owned()));
    };
    let Some(tool) = capabilities::find(name) else {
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

    // 51.5: the agent's rate limit and daily quota are checked and counted
    // before anything runs; a refusal is audited with the agent id.
    if let Err(error) = crate::agents::admit(state, token).await {
        return Ok(crate::agents::refuse(state, token, name, &args, &error).await);
    }

    let outcome = match validate_schema(&(tool.input_schema)(), &args, "arguments") {
        Ok(()) => execute(state, token, name, &args, tool.max_output_bytes).await,
        Err(problem) => Err(bad(format!("invalid arguments: {problem}"))),
    };
    let result = match outcome {
        Ok(reply) => reply,
        Err(error) => {
            let (code, message, _) = error.parts();
            let code = code.to_owned();
            let message = message.to_owned();
            let extra = error.extra().cloned();
            let mut payload = json!({ "error": { "code": code, "message": message } });
            if let (Some(target), Some(extra)) = (payload.as_object_mut(), extra.as_ref()) {
                if let Some(extra) = extra.as_object() {
                    for (key, value) in extra {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
            let text = payload.to_string();
            json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
        }
    };

    let ok = result.get("isError") != Some(&json!(true));
    // 51.6: an order attempt is worth finding by account; a draft tool names
    // it only by id.
    let account = match name {
        "order_propose" | "order_execute" | "ui_command" => args
            .get("accountId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        "order_confirm" | "order_cancel_draft" => match args.get("id").and_then(Value::as_str) {
            Some(id) => crate::agent_trade::draft_account(state, id)
                .await
                .unwrap_or_default(),
            None => None,
        },
        _ => None,
    };
    if let Err(error) = audit::record_for(
        &state.pool,
        token.user_id,
        &crate::agents::actor(&token.id),
        "mcp.call",
        account.as_deref(),
        audit_detail(name, &args),
        if ok { "ok" } else { "error" },
    )
    .await
    {
        tracing::warn!("audit write failed for mcp.call: {error}");
    }
    Ok(result)
}

/// What an audit row keeps. A backtest carries the whole data snapshot in its
/// arguments; the row keeps its size instead of copying it into the log.
fn audit_detail(name: &str, args: &Value) -> Value {
    if name == "backtest_run" {
        return json!({
            "tool": name,
            "sourceBytes": args["source"].as_str().map(str::len).unwrap_or(0),
            "steps": args["config"]["steps"].as_array().map(Vec::len).unwrap_or(0),
            "symbol": args["config"]["symbol"],
        });
    }
    json!({ "tool": name, "arguments": args })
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
    /// `cap` is the row's `max_output_bytes` (51.1): a capability declares its
    /// own bound and the executor enforces exactly that, not a shared guess.
    fn into_value(self, cap: usize) -> Value {
        match self {
            Reply::Data(value) => {
                let value = capped(value, cap);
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
                    {
                        "type": "text",
                        "text": capped(caption, cap).to_string()
                    },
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
    cap: usize,
) -> Result<Value, ApiError> {
    let reply = match name {
        "stats_query" => stats_query(state, token, args).await?,
        "stats_describe" => Reply::Data(crate::stats_registry::describe(state, token).await?),
        "metric_define" => {
            Reply::Data(crate::stats_registry::metric_define(state, token.user_id, args).await?)
        }
        "stats_saved" => {
            Reply::Data(crate::stats_registry::saved(state, token.user_id, args).await?)
        }
        "candles_get" => candles_get(state, args).await?,
        "symbols_search" => symbols_search(state, args).await?,
        "sessions_list" => sessions_list(state).await?,
        "archive_status" => archive_status(state).await?,
        "journal_search" => journal_search(state, token, args).await?,
        "journal_get" => journal_get(state, token, args).await?,
        "journal_stats" => journal_stats(state, token, args).await?,
        "attachment_get" => attachment_get(state, token, args).await?,
        "calendar_events" => calendar_events(state, args).await?,
        "alerts_list" => alerts_list(state, token, args).await?,
        "alerts_create" => alerts_create(state, token, args).await?,
        "alerts_delete" => alerts_delete(state, token, args).await?,
        "order_propose" => {
            let (account, body) = order_body(state, token, args, false).await?;
            let policy = crate::agent_trade::policy(state, token, &account).await?;
            Reply::Data(
                crate::agent_trade::propose(
                    state,
                    token,
                    &account,
                    body,
                    args.get("note").and_then(Value::as_str).unwrap_or_default(),
                    &policy,
                )
                .await?,
            )
        }
        "order_confirm" => {
            let id = required(args, "id")?;
            Reply::Data(crate::agent_trade::confirm(state, token, id).await?)
        }
        "order_execute" => {
            let (account, body) = order_body(state, token, args, true).await?;
            let policy = crate::agent_trade::policy(state, token, &account).await?;
            Reply::Data(
                crate::agent_trade::execute_direct(state, token, &account, body, &policy).await?,
            )
        }
        "order_cancel_draft" => {
            let id = required(args, "id")?;
            Reply::Data(crate::agent_trade::cancel(state, token, id).await?)
        }
        "backtest_run" => {
            let request: crate::backtest::JobRequest = serde_json::from_value(args.clone())
                .map_err(|error| bad(format!("bad run: {error}")))?;
            Reply::Data(
                crate::backtest::submit(
                    axum::extract::State(state.clone()),
                    Some(token_auth(token)),
                    axum::Json(request),
                )
                .await?
                .0,
            )
        }
        "backtest_status" => {
            let mut job = crate::backtest::get(
                axum::extract::State(state.clone()),
                Some(token_auth(token)),
                axum::extract::Path(required(args, "id")?.to_owned()),
            )
            .await?
            .0;
            // Progress and state only: the report has its own tool, and a year
            // of trades in this reply would be truncated to nothing.
            if let Some(object) = job.as_object_mut() {
                object.remove("report");
            }
            Reply::Data(job)
        }
        "backtest_report" => {
            let user_id = mcp_lab_user(state, token).await?;
            Reply::Data(crate::experiments::report_for(
                state,
                user_id,
                required(args, "id")?,
            )?)
        }
        "experiments_list" => {
            let user_id = mcp_lab_user(state, token).await?;
            Reply::Data(json!({ "runs": state.lab().list(user_id) }))
        }
        "experiments_compare" => Reply::Data(experiments_compare(state, token, args).await?),
        "script_list" => {
            let actor = crate::scripts::Actor::token(token)?;
            Reply::Data(crate::scripts::list_for(state, actor.user_id).await?)
        }
        "script_get" => {
            let id = required(args, "id")?;
            let actor = crate::scripts::Actor::token(token)?;
            Reply::Data(crate::scripts::get_for(state, actor.user_id, id).await?)
        }
        "script_create" => {
            let name = required(args, "name")?;
            let source = required(args, "source")?;
            let actor = crate::scripts::Actor::token(token)?;
            Reply::Data(
                crate::scripts::create_for(
                    state,
                    &actor,
                    name,
                    args.get("kind").and_then(Value::as_str),
                    source,
                    args.get("message").and_then(Value::as_str),
                )
                .await?,
            )
        }
        "script_save_version" => {
            let id = required(args, "id")?;
            let source = required(args, "source")?;
            let parent = required_i64(args, "parent")?;
            let actor = crate::scripts::Actor::token(token)?;
            let outcome = crate::scripts::save_version_for(
                state,
                &actor,
                id,
                source,
                args.get("message").and_then(Value::as_str),
                parent,
            )
            .await?;
            if outcome.conflict {
                return Err(stale_conflict("save", &outcome.body));
            }
            Reply::Data(outcome.body)
        }
        "script_restore" => {
            let id = required(args, "id")?;
            let number = required_i64(args, "number")?;
            let parent = args.get("parent").and_then(Value::as_i64);
            let actor = crate::scripts::Actor::token(token)?;
            let outcome = crate::scripts::restore_for(
                state,
                &actor,
                id,
                number,
                args.get("message").and_then(Value::as_str),
                parent,
            )
            .await?;
            if outcome.conflict {
                return Err(stale_conflict("restore", &outcome.body));
            }
            Reply::Data(outcome.body)
        }
        "script_rename" => {
            let id = required(args, "id")?;
            let name = required(args, "name")?;
            let actor = crate::scripts::Actor::token(token)?;
            Reply::Data(
                crate::scripts::patch_for(state, actor.user_id, id, Some(name), None).await?,
            )
        }
        "script_save_draft" => {
            let actor = crate::scripts::Actor::token(token)?;
            let source = required(args, "source")?;
            let message = args.get("message").and_then(Value::as_str);
            if let Some(id) = args
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                let parent = match args.get("parent").and_then(Value::as_i64) {
                    Some(parent) => parent,
                    None => crate::scripts::latest_number(state, actor.user_id, id)
                        .await?
                        .ok_or_else(|| {
                            ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such script")
                        })?,
                };
                let outcome =
                    crate::scripts::save_version_for(state, &actor, id, source, message, parent)
                        .await?;
                if outcome.conflict {
                    return Err(stale_conflict("save_draft", &outcome.body));
                }
                let mut body = outcome.body;
                if let Some(object) = body.as_object_mut() {
                    object.insert("id".to_owned(), json!(id));
                }
                Reply::Data(body)
            } else if let Some(name) = args.get("name").and_then(Value::as_str) {
                Reply::Data(
                    crate::scripts::create_for(
                        state,
                        &actor,
                        name,
                        args.get("kind").and_then(Value::as_str),
                        source,
                        message,
                    )
                    .await?,
                )
            } else {
                return Err(bad("`id` or `name` is required"));
            }
        }
        "script_test" => {
            let symbol = required(args, "symbol")?;
            let from = required_i64(args, "from")?;
            let to = required_i64(args, "to")?;
            let interval = args
                .get("interval")
                .and_then(Value::as_str)
                .or_else(|| args.get("tf").and_then(Value::as_str))
                .or_else(|| args.get("timeframe").and_then(Value::as_str))
                .unwrap_or("5m");
            let source = if let Some(source) = args.get("source").and_then(Value::as_str) {
                source.to_owned()
            } else if let Some(id) = args.get("id").and_then(Value::as_str) {
                let actor = crate::scripts::Actor::token(token)?;
                let detail = crate::scripts::get_for(state, actor.user_id, id).await?;
                let wanted = args.get("version").and_then(Value::as_i64);
                detail["versions"]
                    .as_array()
                    .and_then(|versions| {
                        versions.iter().rev().find(|version| {
                            wanted.is_none_or(|number| version["number"] == json!(number))
                        })
                    })
                    .and_then(|version| version["source"].as_str())
                    .ok_or_else(|| bad("the script version was not found"))?
                    .to_owned()
            } else {
                return Err(bad("`source` or `id` is required"));
            };
            let inputs = args.get("inputs").cloned().unwrap_or_else(|| json!({}));
            let mut report =
                crate::scripts::test_source(state, &source, symbol, interval, from, to, &inputs)
                    .await?;
            if args.get("capture").and_then(Value::as_bool) == Some(true) {
                if !scope_allows(token, "ui") {
                    report["capture"] = json!({
                        "error": { "code": "scope", "message": "the token does not carry the \"ui\" scope" }
                    });
                } else {
                    match crate::ui_bridge::screenshot(state, token).await {
                        Ok((base64, mime)) => {
                            if base64.len() > MAX_IMAGE_BYTES {
                                report["capture"] = json!({
                                    "tooLarge": true,
                                    "bytes": base64.len() / 4 * 3,
                                    "maxBytes": MAX_IMAGE_BYTES
                                });
                            } else {
                                report["capture"] = json!({ "mimeType": mime, "base64": base64 });
                            }
                        }
                        Err(error) => {
                            let (code, message, _) = error.parts();
                            report["capture"] = json!({
                                "error": { "code": code, "message": message }
                            });
                        }
                    }
                }
            }
            Reply::Data(report)
        }
        "script_check" => {
            let source = required(args, "source")?;
            Reply::Data(crate::scripts::check_source(state, source).await?)
        }
        "script_apply" => {
            let id = required(args, "id")?;
            let version = args.get("version").and_then(Value::as_i64);
            let actor = crate::scripts::Actor::token(token)?;
            Reply::Data(crate::scripts::request_apply_for(state, &actor, id, version).await?)
        }
        "script_delete" => {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "agent_cannot_delete",
                "a token cannot delete a script or a version",
            ));
        }
        "ui_state" => Reply::Data(crate::ui_bridge::state(state, token).await?),
        "ui_command" => Reply::Data(crate::ui_bridge::command(state, token, args).await?),
        "ui_screenshot" => {
            let (base64, mime) = crate::ui_bridge::screenshot(state, token).await?;
            if base64.len() > MAX_IMAGE_BYTES {
                // A full-size PNG is not a chat attachment; say how big it is.
                Reply::Data(json!({
                    "tooLarge": true,
                    "bytes": base64.len() / 4 * 3,
                    "maxBytes": MAX_IMAGE_BYTES,
                }))
            } else {
                Reply::Image {
                    base64,
                    mime,
                    caption: json!({ "tool": "ui_screenshot" }),
                }
            }
        }
        "lab_create" => lab_create(state, token, args).await?,
        "lab_list" => lab_list(state, token).await?,
        "lab_get" => lab_get(state, token, args).await?,
        "lab_stats" => lab_stats(state, token, args).await?,
        "lab_equity" => lab_equity(state, token, args).await?,
        "lab_finish" => lab_finish(state, token, args).await?,
        "lab_clone" => lab_clone(state, token, args).await?,
        _ => return Err(bad("unknown tool")),
    };
    Ok(reply.into_value(cap))
}

/// The account and the order body of `order_propose`/`order_execute`. The
/// account must be one the agent may read (51.5); a missing or hidden account
/// is `not_found`, not a mode error.
async fn order_body(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
    require_key: bool,
) -> Result<(String, crate::trading_api::PlaceBody), ApiError> {
    if args.get("confirmUnknown").and_then(Value::as_bool) == Some(true) {
        return Err(crate::agent_trade::human_confirmation_required());
    }
    let account = required(args, "accountId")?.to_owned();
    if !crate::agents::account_visible(state, token, &account).await? {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such account",
        ));
    }
    let side = serde_json::from_value(args.get("side").cloned().unwrap_or(Value::Null))
        .map_err(|_| bad("`side` must be `buy` or `sell`"))?;
    let kind = match args.get("kind").and_then(Value::as_str) {
        None | Some("market") => oc_core::broker::OrderType::Market,
        Some("limit") => oc_core::broker::OrderType::Limit,
        Some("stop") => oc_core::broker::OrderType::Stop,
        Some(other) => return Err(bad(format!("unknown order kind {other:?}"))),
    };
    let lots = args
        .get("lots")
        .and_then(Value::as_f64)
        .ok_or_else(|| bad("`lots` is required"))?;
    if !lots.is_finite() || lots <= 0.0 {
        return Err(bad("`lots` must be positive"));
    }
    let symbol = oc_core::costs::canonical_symbol(required(args, "symbol")?);
    Ok((
        account,
        crate::trading_api::PlaceBody {
            // A draft gets its own key at execution. `order_execute` places at
            // once, so the caller must pass one: a retried tool call with the
            // same key cannot double the order.
            idempotency_key: match args.get("idempotencyKey").and_then(Value::as_str) {
                Some(key) if !key.trim().is_empty() => key.to_owned(),
                _ if require_key => {
                    return Err(bad("`idempotencyKey` is required for `order_execute`"))
                }
                _ => format!(
                    "agent:{}",
                    crate::api_tokens::random_hex::<8>().unwrap_or_default()
                ),
            },
            symbol,
            side,
            kind,
            lots,
            price: args.get("price").and_then(Value::as_f64),
            stop: args.get("stop").and_then(Value::as_f64),
            take: args.get("take").and_then(Value::as_f64),
            plan: None,
            confirm_unknown: false,
        },
    ))
}

/// A token with no stamped user is the owner's, never a global reader.
async fn mcp_lab_user(state: &AppState, token: &TokenRow) -> Result<i64, ApiError> {
    let owner_id = crate::users::resolve_owner_id(&state.pool).await;
    token
        .user_id
        .or(owner_id)
        .ok_or_else(ApiError::unauthorized)
}

/// `experiments_compare`: two records with their reports, by id.
async fn experiments_compare(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Value, ApiError> {
    let user_id = mcp_lab_user(state, token).await?;
    let Some(ids) = args["ids"].as_array().filter(|ids| ids.len() == 2) else {
        return Err(bad("`ids` must hold exactly two run ids"));
    };
    let mut runs = Vec::with_capacity(2);
    for id in ids {
        let Some(id) = id.as_str() else {
            return Err(bad("`ids` holds run ids as strings"));
        };
        let run = state.lab().get(user_id, id).ok_or_else(|| {
            ApiError::new(StatusCode::NOT_FOUND, "no_run", "unknown experiment record")
        })?;
        // The record's `config.steps` is the whole snapshot and the report's
        // trade list is the whole run: neither fits a tool reply, and neither is
        // what a comparison reads. Both have their own routes.
        let mut value = run.clone();
        if let Some(config) = value.get_mut("config").and_then(Value::as_object_mut) {
            config.remove("steps");
        }
        if let Some(strategy) = value.get_mut("strategy").and_then(Value::as_object_mut) {
            strategy.remove("source");
        }
        if let Some(object) = value.as_object_mut() {
            object.remove("trades");
        }
        // A record without a contract size has no computable money (56.13):
        // the entry carries the named reason instead of an empty report.
        value["report"] = match crate::experiments::report(&run) {
            Ok(mut report) => {
                if let Some(object) = report.as_object_mut() {
                    object.remove("trades");
                }
                report
            }
            Err(reason) => json!({ "error": reason }),
        };
        runs.push(value);
    }
    Ok(json!({ "runs": runs }))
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

fn required_i64(args: &Value, key: &str) -> Result<i64, ApiError> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| bad(format!("`{key}` is required")))
}

fn stale_conflict(action: &str, body: &Value) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "stale_version",
        format!(
            "stale {action}; current version is {}",
            body["currentVersion"]
        ),
    )
    .with_extra(json!({ "currentVersion": body["currentVersion"] }))
}

/// Keep a result under `cap`. The biggest top-level array loses its tail
/// first; a long scalar (a trade's saved chart view, an attachment caption)
/// is then cut in place, and if the payload is still too big the largest
/// top-level member is dropped and named in `omitted`. `truncated` is always
/// accurate, and a cut is never silent.
pub(crate) fn capped(mut value: Value, cap: usize) -> Value {
    let mut truncated = value
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    for _ in 0..64 {
        if value.to_string().len() <= cap {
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
    if value.to_string().len() > cap {
        // 51.2: a scalar can be the whole problem; cutting strings keeps the
        // shape parseable.
        truncate_strings(&mut value, 1_024);
        truncated = true;
    }
    let mut omitted: Vec<String> = Vec::new();
    for _ in 0..64 {
        if value.to_string().len() <= cap {
            break;
        }
        let Some((key, len)) = value.as_object().and_then(|object| {
            object
                .iter()
                .filter(|(key, item)| key.as_str() != "truncated" && !item.is_null())
                .map(|(key, item)| (key.clone(), item.to_string().len()))
                .max_by_key(|(_, len)| *len)
        }) else {
            break;
        };
        if len == 0 || value.as_object().is_some_and(|object| object.len() <= 2) {
            break;
        }
        if let Some(object) = value.as_object_mut() {
            object.remove(&key);
        }
        omitted.push(key);
        truncated = true;
    }
    if let Some(object) = value.as_object_mut() {
        if !omitted.is_empty() {
            object.insert("omitted".to_owned(), json!(omitted));
        }
        object.insert("truncated".to_owned(), json!(truncated));
    }
    value
}

fn truncate_strings(value: &mut Value, limit: usize) {
    match value {
        Value::String(text) if text.len() > limit => {
            let mut end = limit;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            let cut = text.len() - end;
            text.truncate(end);
            text.push_str(&format!("…[{cut} bytes cut]"));
        }
        Value::Array(items) => {
            for item in items {
                truncate_strings(item, limit);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                truncate_strings(item, limit);
            }
        }
        _ => {}
    }
}

async fn stats_query(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let mut body: stats::QueryBody =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    body.user_id = token.user_id;
    // The same budget the HTTP route uses: a read token cannot hold a scan.
    let report = state
        .within_query_budget(async { stats::run(state, body).await })
        .await?;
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

async fn journal_search(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Reply, ApiError> {
    let mut query: journal_api::TradeQuery =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    let visible = crate::agents::visible_accounts(state, token).await?;
    query.visible_accounts = Some(visible.accounts);
    query.include_unassigned = visible.unassigned;
    let Json(value) =
        journal_api::list_trades(State(state.clone()), Some(token_auth(token)), Query(query))
            .await?;
    Ok(Reply::Data(value))
}

async fn journal_get(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    let Json(trade) = journal_api::get_trade(
        State(state.clone()),
        Some(token_auth(token)),
        Path(id.to_owned()),
    )
    .await?;
    trade_visible(state, token, trade.account_id()).await?;
    let value = serde_json::to_value(trade).map_err(ApiError::internal)?;
    Ok(Reply::Data(value))
}

async fn journal_stats(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Reply, ApiError> {
    let mut query: journal_api::TradeQuery =
        serde_json::from_value(args.clone()).map_err(|error| bad(error.to_string()))?;
    let visible = crate::agents::visible_accounts(state, token).await?;
    query.visible_accounts = Some(visible.accounts);
    query.include_unassigned = visible.unassigned;
    let Json(value) =
        journal_api::stats(State(state.clone()), Some(token_auth(token)), Query(query)).await?;
    Ok(Reply::Data(value))
}

/// 51.5: a trade without an account, or in an account outside the agent's
/// list, is not there as far as this token is concerned.
pub(crate) async fn trade_visible(
    state: &AppState,
    token: &TokenRow,
    account: Option<&str>,
) -> Result<(), ApiError> {
    // An account is checked even for an unrestricted agent, so another token's
    // lab is never visible; an accountless trade is the owner's.
    let visible = match account {
        Some(account) => crate::agents::account_visible(state, token, account).await?,
        None => {
            crate::agents::visible_accounts(state, token)
                .await?
                .unassigned
        }
    };
    if visible {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such trade",
        ))
    }
}

async fn attachment_get(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    // 51.5: the attachment is visible only if its trade's account is.
    let row: Option<(String, String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT a.path, a.mime, t.account_id, t.user_id FROM attachments a          JOIN trades t ON t.id = a.trade_id WHERE a.id = ?",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some((relative, mime, account, owner)) = row else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such attachment",
        ));
    };
    let owner_id = crate::users::resolve_owner_id(&state.pool).await;
    if owner.or(owner_id) != token.user_id.or(owner_id) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "no such attachment",
        ));
    }
    trade_visible(state, token, account.as_deref()).await?;
    let full = crate::journal_attachments::safe_attachment_path(&state.data_dir(), &relative)
        .map_err(|_| bad("attachment path is not safe"))?;
    let bytes = std::fs::read(full).map_err(|error| {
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

pub(crate) const DRAWINGS: &str = "oc_drawings_";

async fn alerts_list(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let symbol = args.get("symbol").and_then(Value::as_str);
    Ok(Reply::Data(
        armed_alerts_for(state, token.user_id, symbol).await?,
    ))
}

/// The armed alerts, shared by the tool and `ocd://alerts` (51.2).
pub(crate) async fn armed_alerts(
    state: &AppState,
    user_id: Option<i64>,
) -> Result<Value, ApiError> {
    armed_alerts_for(state, user_id, None).await
}

async fn armed_alerts_for(
    state: &AppState,
    user_id: Option<i64>,
    symbol: Option<&str>,
) -> Result<Value, ApiError> {
    // 69.3: only the caller's drawings — another user's armed lines never list.
    // A legacy token with no user_id is the owner, not a global reader.
    let owner_id = crate::users::resolve_owner_id(&state.pool).await;
    let effective = user_id.or(owner_id);
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM kv \
         WHERE key LIKE ? AND deleted = 0 AND COALESCE(user_id, ?) IS ? ORDER BY key",
    )
    .bind(format!("{DRAWINGS}%"))
    .bind(owner_id)
    .bind(effective)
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
    Ok(json!({ "alerts": alerts, "truncated": truncated }))
}

/// A legacy token minted before users existed acts for the owner, so its
/// drawings are stored under the owner's row (the row the UI reads), never
/// under NULL or a made-up id.
async fn drawing_owner(state: &AppState, user_id: Option<i64>) -> Result<i64, ApiError> {
    match user_id {
        Some(id) => Ok(id),
        None => crate::users::resolve_owner_id(&state.pool)
            .await
            .ok_or_else(ApiError::unauthorized),
    }
}

async fn drawings_of(state: &AppState, user_id: i64, symbol: &str) -> Result<Vec<Value>, ApiError> {
    let value = crate::kv::get_value(&state.pool, Some(user_id), &format!("{DRAWINGS}{symbol}"))
        .await
        .map_err(ApiError::internal)?;
    Ok(value
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default())
}

async fn write_drawings(
    state: &AppState,
    user_id: i64,
    symbol: &str,
    rows: &[Value],
) -> Result<(), ApiError> {
    let key = format!("{DRAWINGS}{symbol}");
    let value = serde_json::to_string(rows).map_err(ApiError::internal)?;
    let now = crate::now_seconds();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let current: Option<(i64,)> =
        sqlx::query_as("SELECT rev FROM kv WHERE user_id = ? AND key = ?")
            .bind(user_id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    let rev = match current {
        Some((rev,)) => {
            sqlx::query(
                "UPDATE kv SET value = ?, rev = ?, updated_at = ?, deleted = 0 \
                 WHERE user_id = ? AND key = ?",
            )
            .bind(&value)
            .bind(rev + 1)
            .bind(now)
            .bind(user_id)
            .bind(&key)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
            rev + 1
        }
        None => {
            sqlx::query(
                "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, ?, ?, 1, ?)",
            )
            .bind(user_id)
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
        user_id,
    });
    // An alert is a drawing with `alertEnabled`; the UI and MCP both land
    // here, so one publish covers whichever wrote it (51.2).
    state.resource_changed(crate::mcp_resources::ALERTS_URI);
    Ok(())
}

async fn alerts_create(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Reply, ApiError> {
    let symbol = required(args, "symbol")?.to_owned();
    let price = args
        .get("price")
        .and_then(Value::as_f64)
        .ok_or_else(|| bad("`price` is required"))?;
    let user_id = drawing_owner(state, token.user_id).await?;
    let mut rows = drawings_of(state, user_id, &symbol).await?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    // Fixed width: the conformance report compares reply sizes between runs.
    let id = format!("mcp-{nanos:016x}");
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
    write_drawings(state, user_id, &symbol, &rows).await?;
    Ok(Reply::Data(
        json!({ "created": true, "symbol": symbol, "id": id, "truncated": false }),
    ))
}

async fn alerts_delete(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Reply, ApiError> {
    let symbol = required(args, "symbol")?.to_owned();
    let id = required(args, "id")?;
    let user_id = drawing_owner(state, token.user_id).await?;
    let mut rows = drawings_of(state, user_id, &symbol).await?;
    let before = rows.len();
    rows.retain(|row| row.get("id").and_then(Value::as_str) != Some(id));
    let deleted = rows.len() != before;
    if deleted {
        write_drawings(state, user_id, &symbol, &rows).await?;
    }
    Ok(Reply::Data(
        json!({ "deleted": deleted, "symbol": symbol, "id": id, "truncated": false }),
    ))
}

/// Basic-auth encoding, shared with the proxy handshake (66.1).
pub(crate) fn base64(bytes: &[u8]) -> String {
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

pub(crate) fn object(properties: Value, required: Value) -> Value {
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), properties);
    if required != json!([]) {
        schema.insert("required".into(), required);
    }
    Value::Object(schema)
}

pub(crate) fn ui_command_schema() -> Value {
    object(
        json!({
            "command": { "type": "string", "description": "Command id, e.g. chart.symbol or trade.market" },
            "params": { "type": "object", "description": "Arguments the command takes" },
            "accountId": { "type": "string", "description": "Required by a money command: the account whose mode and caps apply" }
        }),
        json!(["command"]),
    )
}

pub(crate) fn backtest_run_schema() -> Value {
    object(
        json!({
            "source": { "type": "string", "description": "The strategy's JavaScript source" },
            "config": { "type": "object", "description": "The run config: symbol, steps, spec, costs, seed, inputs (as the HTTP route takes it)" }
        }),
        json!(["source", "config"]),
    )
}

pub(crate) fn experiments_compare_schema() -> Value {
    object(
        json!({
            "ids": {
                "type": "array",
                "items": { "type": "string" },
                "minItems": 2,
                "maxItems": 2,
                "description": "Two experiment record ids"
            }
        }),
        json!(["ids"]),
    )
}

pub(crate) fn empty_schema() -> Value {
    object(json!({}), json!([]))
}

pub(crate) fn id_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "Trade or attachment id" } }),
        json!(["id"]),
    )
}

pub(crate) fn script_create_schema() -> Value {
    object(
        json!({
            "name": { "type": "string", "description": "Script name" },
            "kind": { "type": "string", "description": "Script kind, default indicator" },
            "source": { "type": "string", "description": "Script source text" },
            "message": { "type": "string", "description": "Version message" }
        }),
        json!(["name", "source"]),
    )
}

pub(crate) fn script_id_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "Script id" } }),
        json!(["id"]),
    )
}

pub(crate) fn script_save_version_schema() -> Value {
    object(
        json!({
            "id": { "type": "string", "description": "Script id" },
            "source": { "type": "string", "description": "New source text" },
            "parent": { "type": "integer", "description": "Version number the save was made from" },
            "message": { "type": "string", "description": "Version message" }
        }),
        json!(["id", "source", "parent"]),
    )
}

pub(crate) fn script_save_draft_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Existing script id; omit to create one with `name`" },
            "name": { "type": "string", "description": "Script name when creating" },
            "kind": { "type": "string", "description": "Script kind, default indicator" },
            "source": { "type": "string", "description": "Draft source text" },
            "message": { "type": "string", "description": "Version message" },
            "parent": { "type": "integer", "description": "Version number the draft was made from; defaults to the latest" }
        },
        "required": ["source"],
        "additionalProperties": false
    })
}

pub(crate) fn script_test_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source": { "type": "string", "description": "Script source to test; or use `id` + optional `version`" },
            "id": { "type": "string", "description": "Stored script id to test" },
            "version": { "type": "integer", "description": "Stored version to test; default latest" },
            "symbol": { "type": "string", "description": "Archive symbol, e.g. EURUSD" },
            "interval": { "type": "string", "description": "1m, 5m, 15m, 30m, 1h, 4h or 1d" },
            "from": { "type": "integer", "description": "Epoch seconds, inclusive" },
            "to": { "type": "integer", "description": "Epoch seconds, exclusive" },
            "inputs": { "type": "object", "description": "Resolved input values by name" },
            "capture": { "type": "boolean", "description": "Include a chart capture when a terminal tab is connected" }
        },
        "required": ["symbol", "from", "to"],
        "additionalProperties": false
    })
}

pub(crate) fn script_check_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source": { "type": "string", "description": "Script source to check (TypeScript or JavaScript)" }
        },
        "required": ["source"],
        "additionalProperties": false
    })
}

pub(crate) fn script_apply_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Script id" },
            "version": { "type": "integer", "description": "Version to apply; default latest" }
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

pub(crate) fn script_restore_schema() -> Value {
    object(
        json!({
            "id": { "type": "string", "description": "Script id" },
            "number": { "type": "integer", "description": "Version number to restore" },
            "parent": { "type": "integer", "description": "Current version the restore was made from" },
            "message": { "type": "string", "description": "Version message" }
        }),
        json!(["id", "number"]),
    )
}

pub(crate) fn script_rename_schema() -> Value {
    object(
        json!({
            "id": { "type": "string", "description": "Script id" },
            "name": { "type": "string", "description": "New script name" }
        }),
        json!(["id", "name"]),
    )
}

/// The lab tools take an account id, not a trade id.
pub(crate) fn lab_id_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "Lab account id" } }),
        json!(["id"]),
    )
}

pub(crate) fn stats_schema() -> Value {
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
            "metric": { "type": "string", "description": "One of range, true_range, open_to_close, high_from_open, low_from_open, abs_return, volume — or a named metric from stats_describe" },
            "unit": { "type": "string", "enum": ["price","ticks","pips","percent"], "description": "Defaults to the named metric's unit, else price" },
            "group_by": { "type": "string", "enum": ["session_hour","clock_hour","weekday","month","day","symbol"] },
            "aggregates": { "type": "array", "items": { "type": "string", "enum": ["count","min","max","mean","median","p10","p25","p75","p90","stddev"] }, "description": "Defaults to the named metric's aggregates, else count/min/max/mean/median" },
            "with_days": { "type": "boolean", "description": "Add the dates behind min and max" }
        }),
        json!(["symbols", "from", "to"]),
    )
}

pub(crate) fn metric_define_schema() -> Value {
    object(
        json!({
            "name": { "type": "string", "description": "Identifier; cannot shadow a built-in metric" },
            "description": { "type": "string" },
            "metric": { "type": "string", "enum": oc_core::stats::Metric::NAMES },
            "unit": { "type": "string", "enum": oc_core::stats::Unit::NAMES, "description": "Default price" },
            "aggregates": { "type": "array", "items": { "type": "string", "enum": oc_core::stats::Aggregate::NAMES }, "description": "Default [\"mean\"]" }
        }),
        json!(["name", "metric"]),
    )
}

pub(crate) fn stats_saved_schema() -> Value {
    object(
        json!({
            "action": { "type": "string", "enum": ["list", "save", "run", "remove"], "description": "Default list" },
            "name": { "type": "string", "description": "The saved query's name" },
            "description": { "type": "string" },
            "query": { "type": "object", "description": "A complete stats_query body, validated before it is stored" }
        }),
        json!([]),
    )
}

pub(crate) fn order_schema() -> Value {
    object(
        json!({
            "accountId": { "type": "string", "description": "The account (paper, lab, demo or live)" },
            "symbol": { "type": "string", "description": "Terminal id, e.g. EURUSD" },
            "side": { "type": "string", "enum": ["buy", "sell"] },
            "kind": { "type": "string", "enum": ["market", "limit", "stop"], "description": "Default market" },
            "lots": { "type": "number", "description": "Positive; the agent's caps apply on top" },
            "price": { "type": "number" },
            "stop": { "type": "number" },
            "take": { "type": "number" },
            "idempotencyKey": { "type": "string", "description": "Required: a retry with the same key cannot double the order" }
        }),
        json!(["accountId", "symbol", "side", "lots", "idempotencyKey"]),
    )
}

pub(crate) fn order_propose_schema() -> Value {
    let mut schema = order_schema();
    if let Some(map) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        map.remove("idempotencyKey");
        map.insert(
            "note".to_owned(),
            json!({ "type": "string", "description": "Why this trade; shown to the owner" }),
        );
    }
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|key| key != "idempotencyKey");
    }
    schema
}

pub(crate) fn order_draft_schema() -> Value {
    object(
        json!({ "id": { "type": "string", "description": "The draft id" } }),
        json!(["id"]),
    )
}

pub(crate) fn candles_schema() -> Value {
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

pub(crate) fn symbols_schema() -> Value {
    object(
        json!({
            "query": { "type": "string", "description": "Case-insensitive substring of the id, name or display name" },
            "limit": { "type": "integer", "description": "Default 50, at most 200" }
        }),
        json!([]),
    )
}

pub(crate) fn journal_search_schema() -> Value {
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

pub(crate) fn calendar_schema() -> Value {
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

pub(crate) fn alerts_list_schema() -> Value {
    object(
        json!({ "symbol": { "type": "string", "description": "Optional; every symbol when absent" } }),
        json!([]),
    )
}

pub(crate) fn alerts_create_schema() -> Value {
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

pub(crate) fn alerts_delete_schema() -> Value {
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
pub(crate) async fn lab_owned(
    state: &AppState,
    token: &TokenRow,
    id: &str,
) -> Result<(), ApiError> {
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
    // 51.6 / 70.25: a rolled-back lab takes every row keyed by its account.
    crate::accounts::delete_account_rows(&state.pool, id)
        .await
        .map_err(ApiError::internal)?;
    sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    state.paper().forget(id).await;
    state.broker_adapters().forget(id);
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
        cost_profile: args
            .get("costProfile")
            .and_then(Value::as_str)
            .map(str::to_owned),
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
    let Json(created) =
        crate::accounts::create(State(state.clone()), Some(token_auth(token)), Json(body)).await?;
    settle_quota(state, token, &created.id).await?;
    Ok(Reply::Data(
        serde_json::to_value(created).map_err(ApiError::internal)?,
    ))
}

pub(crate) fn token_auth(token: &TokenRow) -> axum::Extension<crate::auth::AuthInfo> {
    axum::Extension(
        crate::auth::AuthInfo::api_token_named(token.id.clone()).with_user_id(token.user_id),
    )
}

async fn lab_list(state: &AppState, token: &TokenRow) -> Result<Reply, ApiError> {
    let Json(rows) = crate::lab_api::list(State(state.clone()), Some(token_auth(token))).await?;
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
    let Json(page) = crate::lab_api::get(
        State(state.clone()),
        Some(token_auth(token)),
        Path(id.to_owned()),
    )
    .await?;
    Ok(Reply::Data(page))
}

async fn lab_stats(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let query = crate::journal_api::TradeQuery {
        accounts: Some(id.to_owned()),
        ..Default::default()
    };
    let Json(stats) =
        crate::journal_api::stats(State(state.clone()), Some(token_auth(token)), Query(query))
            .await?;
    Ok(Reply::Data(stats))
}

async fn lab_equity(state: &AppState, token: &TokenRow, args: &Value) -> Result<Reply, ApiError> {
    let id = required(args, "id")?;
    lab_owned(state, token, id).await?;
    let Json(page) = crate::lab_api::get(
        State(state.clone()),
        Some(token_auth(token)),
        Path(id.to_owned()),
    )
    .await?;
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
        let value = capped(json!({ "rows": rows }), CAP_BYTES);
        assert_eq!(value["truncated"], true);
        assert!(value.to_string().len() <= CAP_BYTES);
        assert!(!value["rows"].as_array().unwrap().is_empty());
    }

    /// 51.2 — a long scalar or a big nested object has no array to trim; the
    /// result is still bounded and says what was cut.
    #[test]
    fn the_cap_cuts_a_long_scalar_and_names_the_cut() {
        let value = capped(
            json!({
                "id": "t-1",
                "viewState": "x".repeat(90_000),
                "note": "y".repeat(90_000),
                "rows": [1, 2, 3],
            }),
            4_000,
        );
        assert_eq!(value["truncated"], true);
        assert!(
            value.to_string().len() <= 4_200,
            "{}",
            value.to_string().len()
        );
        let text = value.to_string();
        assert!(
            text.contains("bytes cut") || text.contains("omitted"),
            "{text:.200}"
        );
        assert_eq!(value["id"], "t-1");
    }

    /// 51.1 — the bound is the capability row's, so a tool may declare a
    /// smaller one than the shared default and the executor honours it.
    #[test]
    fn the_cap_comes_from_the_capability_row() {
        let rows: Vec<Value> = (0..2_000).map(|i| json!({ "i": i })).collect();
        let value = capped(json!({ "rows": rows }), 512);
        assert_eq!(value["truncated"], true);
        assert!(
            value.to_string().len() <= 512,
            "{}",
            value.to_string().len()
        );
    }

    #[test]
    fn a_small_payload_is_untouched_and_not_truncated() {
        let value = capped(json!({ "rows": [1, 2, 3] }), CAP_BYTES);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["rows"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn every_registered_tool_has_a_schema_and_a_scope() {
        // 51.1: the list lives in `capabilities.rs`; this only pins what
        // `tools/list` shows on top of it.
        let tools = capabilities::all();
        assert_eq!(tools.len(), 46, "30 + five backtest + eleven script tools");
        for tool in &tools {
            let schema = (tool.input_schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert!(schema["properties"].is_object(), "{}", tool.name);
            assert!(!tool.summary.is_empty(), "{}", tool.name);
            let listed = listed(tool);
            assert_eq!(listed["name"], tool.name);
            assert_eq!(
                listed["annotations"]["readOnlyHint"],
                json!(tool.effect == Effect::ReadOnly),
                "{}",
                tool.name
            );
        }
        assert_eq!(SPEC_REVISION, "2026-07-28");
    }
}

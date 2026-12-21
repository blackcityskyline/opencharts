//! 48.3 — `POST /mcp`: JSON-RPC 2.0 over Streamable HTTP, a bearer API token,
//! the scope checked per tool, every payload capped, every call audited.
//!
//! One test function on purpose: `OCD_DATA_DIR` is process-wide, and the
//! attachment tool reads a file under it (same reason as
//! `tests/journal_attachments.rs`).

use std::net::SocketAddr;
use std::path::PathBuf;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use futures_util::StreamExt;
use ocd::{
    app,
    archive::{Archive, Candle},
    db,
    oanda::{CandleRequest, Instrument, Symbol},
    pricing::BoxFuture,
    source::{MarketSource, SourceId},
    AppState,
};
use serde_json::{json, Value};
use tokio::time::{timeout, Duration};
use tower::ServiceExt;

const TICK: &str = "1e-5";
const FROM: i64 = 1_774_224_000; // 2026-03-23T00:00:00Z
const DAY_BARS: usize = 1_440;

fn request(method: Method, uri: &str, body: Option<Value>, bearer: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1 << 22).await.expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

async fn mcp(state: &AppState, token: &str, payload: Value) -> Value {
    body(
        call(
            state,
            request(Method::POST, "/mcp", Some(payload), Some(token)),
        )
        .await,
    )
    .await
}

async fn tool(state: &AppState, token: &str, name: &str, args: Value) -> Value {
    mcp(
        state,
        token,
        rpc(9, "tools/call", json!({ "name": name, "arguments": args })),
    )
    .await
}

/// The text block of a successful tool result, parsed back.
fn data(response: &Value) -> Value {
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], false, "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).expect("json payload")
}

struct FakeSource;

impl MarketSource for FakeSource {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }
    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
        Box::pin(async { Err("unused".to_owned()) })
    }
    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
        instruments
            .iter()
            .map(|instrument| {
                let display = instrument.display_name.clone();
                Symbol {
                    id: ocd::oanda::from_instrument(&instrument.name),
                    name: instrument.name.clone(),
                    display_name: Some(display),
                    category: "FOREX".to_owned(),
                    contract_size: 100_000.0,
                    tick_size: 0.000_01,
                    tick_value: 0.1,
                    margin_percent: 2.0,
                    max_leverage: 50.0,
                    commission: 0.0,
                    swap_long: 0.0,
                    swap_short: 0.0,
                    trading_hours_start: None,
                    trading_hours_end: None,
                    is_active: true,
                    source: "oanda".to_owned(),
                    market: "fx".to_owned(),
                    lot_step: 0.0,
                    min_lot: 0.0,
                    max_lot: 0.0,
                    min_stop: 0.0,
                }
            })
            .collect()
    }
    fn candles(
        &self,
        _request: CandleRequest,
    ) -> BoxFuture<Result<Vec<ocd::oanda::Candle>, String>> {
        Box::pin(async { Err("unused".to_owned()) })
    }
    fn stream(&self, _symbols: Vec<String>) -> BoxFuture<Result<ocd::pricing::LineFeed, String>> {
        Box::pin(async { Err("unused".to_owned()) })
    }
}

fn bars() -> Vec<Candle> {
    (0..DAY_BARS)
        .map(|index| {
            let base = 1.100_00 + (index % 37) as f64 / 1e5;
            Candle {
                time: FROM + index as i64 * 60,
                open: base,
                high: base + 0.000_2,
                low: base - 0.000_2,
                close: base + 0.000_05,
                volume: 1.0,
            }
        })
        .collect()
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            None,
        ),
    )
    .await;
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

/// One authenticated POST with the session cookie.
async fn session_call(state: &AppState, uri: &str, body: Value, cookie: &str) -> Response {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, format!("ocd_session={cookie}"))
        .body(Body::from(body.to_string()))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    call(state, request).await
}

/// Set the PIN once; a second `mint` would be refused with "already set".
async fn set_pin(state: &AppState) {
    let cookie = login(state).await;
    let pinned = session_call(
        state,
        "/api/trading/pin",
        json!({ "pin": "123456" }),
        &cookie,
    )
    .await;
    assert_eq!(pinned.status(), StatusCode::OK);
}

/// Login, unlock and mint one token. Returns its plaintext.
async fn mint(state: &AppState, label: &str, scopes: Value) -> String {
    mint_with(state, label, scopes, json!({})).await
}

/// The same, with the 51.5 agent fields (kind, accounts, limits).
async fn mint_with(state: &AppState, label: &str, scopes: Value, extra: Value) -> String {
    let cookie = login(state).await;
    let unlock = session_call(
        state,
        "/api/trading/unlock",
        json!({ "pin": "123456" }),
        &cookie,
    )
    .await;
    let trading = unlock
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_trading=")
        .expect("cookie name")
        .to_owned();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/api-tokens")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("ocd_session={cookie}; ocd_trading={trading}"),
        )
        .body(Body::from({
            let mut body = json!({ "label": label, "scopes": scopes });
            if scopes
                .as_array()
                .is_some_and(|list| list.iter().any(|scope| scope == "trade"))
            {
                // A `trade` token needs a lot cap; the lab tools keep it small.
                body["maxLots"] = json!(1.0);
                body["symbols"] = json!(["EURUSD"]);
            }
            if let Some(fields) = extra.as_object() {
                for (key, value) in fields {
                    body[key] = value.clone();
                }
            }
            body.to_string()
        }))
        .expect("request");
    let payload = body(call(state, request).await).await;
    payload["token"]
        .as_str()
        .unwrap_or_else(|| panic!("mint failed: {payload}"))
        .to_owned()
}

/// The fixture database: one day of M1 bars, one calendar event, one journal
/// trade with a note and a tag, and one attachment file.
async fn fixture() -> (AppState, PathBuf) {
    let root = PathBuf::from("/tmp/opencode/ocd-mcp-test");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shots")).expect("data dir");
    std::env::set_var("OCD_DATA_DIR", &root);

    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    state.add_source(std::sync::Arc::new(FakeSource));
    state.interest().set_source_instruments(
        SourceId::Oanda,
        &[Instrument {
            market_hours: None,
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            quote_currency: "USD".to_owned(),
            margin_rate: 0.02,
        }],
    );
    Archive::new(pool.clone())
        .write_m1("oanda", "EURUSD", TICK, &bars())
        .await
        .expect("seed bars");

    sqlx::query(
        "INSERT INTO calendar_events (id, ts, currency, title, impact, forecast, source, updated_at) \
         VALUES ('ev-1', ?, 'USD', 'Nonfarm Payrolls', 'high', '200K', 'test', 0)",
    )
    .bind(FROM + 3_600)
    .execute(&pool)
    .await
    .expect("calendar");

    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, closed_at, status, tick_size, lots_total, \
         entry_avg, exit_avg, gross, net, source, created_at, updated_at) \
         VALUES ('t-1', 'EURUSD', 'buy', ?, ?, 'closed', '0.0001', 1.0, 11000, 10990, -100, -100, \
         'manual', ?, ?)",
    )
    .bind(FROM)
    .bind(FROM + 600)
    .bind(FROM)
    .bind(FROM)
    .execute(&pool)
    .await
    .expect("trade");
    sqlx::query(
        "INSERT INTO notes (id, trade_id, ts, body_md) VALUES ('n-1', 't-1', ?, 'Waited for the retest')",
    )
    .bind(FROM + 900)
    .execute(&pool)
    .await
    .expect("note");
    sqlx::query("INSERT INTO tags (id, name, color) VALUES ('g-1', 'breakout', '#f00')")
        .execute(&pool)
        .await
        .expect("tag");
    sqlx::query("INSERT INTO trade_tags (trade_id, tag_id) VALUES ('t-1', 'g-1')")
        .execute(&pool)
        .await
        .expect("trade tag");

    let image = b"\x89PNG\r\n\x1a\nnot really a png";
    std::fs::write(root.join("shots/a.png"), image).expect("attachment file");
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, taken_at, mime, bytes, pinned) \
         VALUES ('a-1', 't-1', 'upload', 'shots/a.png', ?, 'image/png', ?, 1)",
    )
    .bind(FROM + 120)
    .bind(image.len() as i64)
    .execute(&pool)
    .await
    .expect("attachment");

    (state, root)
}

#[tokio::test]
async fn the_mcp_endpoint_speaks_json_rpc_with_per_tool_scopes_caps_and_audit() {
    let (state, root) = fixture().await;
    set_pin(&state).await;
    let read = mint(&state, "reader", json!(["read"])).await;
    let full = mint(&state, "assistant", json!(["read", "journal"])).await;

    // No token, and a token nobody issued: 401 before any JSON-RPC.
    let anonymous = call(
        &state,
        request(Method::POST, "/mcp", Some(rpc(1, "ping", json!({}))), None),
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let unknown = call(
        &state,
        request(
            Method::POST,
            "/mcp",
            Some(rpc(1, "ping", json!({}))),
            Some("ocd_nope"),
        ),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);

    // A notification gets 202 and no body.
    let notification = call(
        &state,
        request(
            Method::POST,
            "/mcp",
            Some(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
            Some(&full),
        ),
    )
    .await;
    assert_eq!(notification.status(), StatusCode::ACCEPTED);
    assert_eq!(
        to_bytes(notification.into_body(), 1024)
            .await
            .expect("body")
            .len(),
        0
    );

    // The legacy handshake every current client opens with.
    let initialized = mcp(
        &state,
        &full,
        rpc(2, "initialize", json!({ "protocolVersion": "2025-06-18" })),
    )
    .await;
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(initialized["result"]["serverInfo"]["name"], "opencharts");
    assert!(initialized["result"]["capabilities"]["tools"].is_object());

    // The modern revision is advertised through discovery.
    let discovered = mcp(&state, &full, rpc(3, "server/discover", json!({}))).await;
    assert_eq!(discovered["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(
        discovered["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "opencharts"
    );

    assert_eq!(
        mcp(&state, &full, rpc(4, "ping", json!({}))).await["result"],
        json!({})
    );
    assert_eq!(
        mcp(&state, &full, rpc(5, "bogus/method", json!({}))).await["error"]["code"],
        -32601
    );

    // Every tool, with a schema, and a deterministic order.
    let listed = mcp(&state, &full, rpc(6, "tools/list", json!({}))).await;
    let tools = listed["result"]["tools"].as_array().expect("tools");
    // 52.6 added seven lab tools, 51.4 three statistics tools, 56.11 five
    // backtest tools, 73.1 seven script tools; this token carries `read` and
    // `journal`.
    assert_eq!(tools.len(), 32, "{listed}");
    for tool in tools {
        assert!(tool["inputSchema"].is_object(), "{tool}");
        // 51.1: no `outputSchema` in `tools/list` — replies are content blocks,
        // and MCP would require `structuredContent` for an advertised schema.
        assert!(tool.get("outputSchema").is_none(), "{tool}");
        assert!(tool["description"]
            .as_str()
            .is_some_and(|text| !text.is_empty()));
        // 51.1: annotations come from the registry's `effect` and
        // `idempotent`, never hand-written per tool.
        let name = tool["name"].as_str().expect("name");
        let annotations = &tool["annotations"];
        let writes = matches!(
            name,
            "alerts_create"
                | "alerts_delete"
                | "lab_create"
                | "lab_finish"
                | "lab_clone"
                | "metric_define"
                | "stats_saved"
                | "order_propose"
                | "order_confirm"
                | "order_execute"
                | "order_cancel_draft"
                | "backtest_run"
                | "script_create"
                | "script_save_version"
                | "script_restore"
                | "script_rename"
                | "script_delete"
        );
        assert_eq!(annotations["readOnlyHint"], json!(!writes), "{name}");
        assert_eq!(annotations["openWorldHint"], json!(false), "{name}");
        let destructive = matches!(
            name,
            "alerts_delete" | "lab_finish" | "stats_saved" | "script_delete"
        );
        assert_eq!(annotations["destructiveHint"], json!(destructive), "{name}");
        let idempotent = !matches!(
            name,
            "alerts_create"
                | "lab_create"
                | "lab_finish"
                | "lab_clone"
                | "order_propose"
                | "order_confirm"
                | "order_execute"
                | "backtest_run"
                | "script_create"
                | "script_save_version"
                | "script_restore"
                | "script_delete"
        );
        assert_eq!(annotations["idempotentHint"], json!(idempotent), "{name}");
    }
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"stats_query") && names.contains(&"alerts_delete"));

    // A `read` token sees only the read tools.
    let read_list = mcp(&state, &read, rpc(7, "tools/list", json!({}))).await;
    let read_names: Vec<&str> = read_list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    // 56.11 added four read tools beside `backtest_run`; 73.1 added
    // `script_list` and `script_get`.
    assert_eq!(read_names.len(), 14, "{read_list}");
    assert_eq!(read_names[1], "stats_describe");
    assert!(!read_names.contains(&"journal_get"));
    assert!(!read_names.contains(&"alerts_create"));
    assert!(!read_names.contains(&"metric_define"));

    // A `trade` token also sees the three trade-scoped lab tools; 56.11's
    // `backtest_run` needs `journal`, so it is not among them: 23 in all.
    let trading = mint(&state, "bot", json!(["read", "journal", "trade"])).await;
    let trade_list = mcp(&state, &trading, rpc(8, "tools/list", json!({}))).await;
    let trade_names: Vec<&str> = trade_list["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(trade_names.len(), 35, "{trade_list}");
    // 51.6: the order tools wait for a mode row on some account.
    assert!(!trade_names.contains(&"order_propose"));
    assert!(trade_names.contains(&"lab_create") && trade_names.contains(&"lab_finish"));

    // 51.1 — every row in the registry has a dispatch arm: an empty argument
    // list reaches the handler (and fails on its argument, or succeeds), it
    // never falls through to "unknown tool".
    for name in &trade_names {
        let called = tool(&state, &trading, name, json!({})).await;
        assert!(called.get("error").is_none(), "{name}: {called}");
        let text = called["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(!text.contains("unknown tool"), "{name}: {called}");
    }

    // Each tool, once, with a fixture behind it.
    let stats = data(
        &tool(
            &state,
            &full,
            "stats_query",
            json!({
                "symbols": ["EURUSD"],
                "from": "2026-03-23",
                "to": "2026-03-24",
                "timezone": "Europe/London",
                "group_by": "clock_hour",
                "metric": "range",
                "unit": "pips",
                "with_days": true
            }),
        )
        .await,
    );
    assert!(
        !stats["groups"].as_array().expect("groups").is_empty(),
        "{stats}"
    );

    let candles = data(
        &tool(
            &state,
            &full,
            "candles_get",
            json!({ "symbol": "EURUSD", "from": FROM, "to": FROM + 3_600 }),
        )
        .await,
    );
    assert_eq!(
        candles["rows"].as_array().expect("rows").len(),
        60,
        "{candles}"
    );
    assert_eq!(candles["truncated"], false);

    let symbols = data(&tool(&state, &full, "symbols_search", json!({ "query": "eur" })).await);
    assert_eq!(symbols["symbols"][0]["id"], "EURUSD", "{symbols}");

    let sessions = data(&tool(&state, &full, "sessions_list", json!({})).await);
    assert_eq!(sessions["sessions"].as_array().expect("sessions").len(), 3);
    assert_eq!(sessions["sessions"][1]["start"], "08:00");

    let archive = data(&tool(&state, &full, "archive_status", json!({})).await);
    assert!(archive["dbBytes"].as_i64().unwrap() > 0, "{archive}");

    let search = data(
        &tool(
            &state,
            &full,
            "journal_search",
            json!({ "symbol": "EURUSD" }),
        )
        .await,
    );
    assert_eq!(
        search["trades"].as_array().expect("trades").len(),
        1,
        "{search}"
    );

    let trade = data(&tool(&state, &full, "journal_get", json!({ "id": "t-1" })).await);
    assert_eq!(
        trade["notes"].as_array().expect("notes").len(),
        1,
        "{trade}"
    );
    assert_eq!(trade["tags"][0]["name"], "breakout");

    let journal = data(&tool(&state, &full, "journal_stats", json!({})).await);
    assert!(journal.as_object().is_some(), "{journal}");

    // 51.4 — the engine describes itself, and a named metric is data: it is
    // validated by the query's own parsers and resolves to the same report as
    // the hand-written query.
    let window = json!({
        "symbols": ["EURUSD"],
        "from": "2026-03-23",
        "to": "2026-03-24",
        "timezone": "Europe/London",
        "group_by": "clock_hour",
        "metric": "range",
        "unit": "pips",
        "aggregates": ["mean", "p90"],
    });
    let inline = data(&tool(&state, &full, "stats_query", window.clone()).await);
    assert!(!inline["groups"].as_array().expect("groups").is_empty());

    let described = data(&tool(&state, &read, "stats_describe", json!({})).await);
    let metric_names = |payload: &Value| -> Vec<String> {
        payload["price"]["metrics"]
            .as_array()
            .expect("metrics")
            .iter()
            .filter_map(|row| row["name"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        metric_names(&described),
        vec![
            "range",
            "true_range",
            "open_to_close",
            "high_from_open",
            "low_from_open",
            "abs_return",
            "volume"
        ],
        "{described}"
    );
    assert_eq!(described["price"]["limits"]["cells"], 10_000);
    assert!(described["journal"]["group_by"]
        .as_array()
        .expect("group_by")
        .contains(&json!("tag")));
    assert_eq!(described["metrics"], json!([]), "{described}");

    let defined = data(
        &tool(
            &state,
            &full,
            "metric_define",
            json!({
                "name": "london_range",
                "description": "Mean London range in pips",
                "metric": "range",
                "unit": "pips",
                "aggregates": ["mean", "p90"],
            }),
        )
        .await,
    );
    assert_eq!(defined["defined"], "london_range", "{defined}");
    let described = data(&tool(&state, &full, "stats_describe", json!({})).await);
    assert_eq!(described["metrics"][0]["name"], "london_range");
    assert_eq!(described["metrics"][0]["unit"], "pips");
    assert_eq!(
        described["metrics"][0]["aggregates"],
        json!(["mean", "p90"])
    );

    // The named metric needs no unit or aggregates of its own at query time.
    let mut named_window = window.clone();
    named_window["metric"] = json!("london_range");
    named_window["unit"] = Value::Null;
    named_window["aggregates"] = Value::Null;
    let named = data(&tool(&state, &full, "stats_query", named_window).await);
    assert_eq!(named["unit"], "pips", "{named}");
    assert_eq!(named["groups"], inline["groups"], "{named}");

    // An invalid expression is refused with the parser's message, and a name
    // cannot shadow a primitive or smuggle a statement.
    let refused = tool(
        &state,
        &full,
        "metric_define",
        json!({ "name": "bad_metric", "metric": "range; DROP TABLE trades" }),
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let message = refused["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(message.contains("unknown metric"), "{message}");
    let shadow = tool(
        &state,
        &full,
        "metric_define",
        json!({ "name": "range", "metric": "range" }),
    )
    .await;
    assert_eq!(shadow["result"]["isError"], true, "{shadow}");
    let statement = tool(
        &state,
        &full,
        "metric_define",
        json!({ "name": "x; DELETE FROM trades", "metric": "range" }),
    )
    .await;
    assert_eq!(statement["result"]["isError"], true, "{statement}");

    // A saved query is validated by the same function that would run it.
    let saved = data(
        &tool(
            &state,
            &full,
            "stats_saved",
            json!({ "action": "save", "name": "london_open_volatility", "description": "Clock-hour range", "query": window }),
        )
        .await,
    );
    assert_eq!(saved["saved"], "london_open_volatility", "{saved}");
    let listed = data(&tool(&state, &full, "stats_saved", json!({ "action": "list" })).await);
    assert_eq!(listed["saved"][0]["name"], "london_open_volatility");
    assert_eq!(listed["saved"][0]["query"]["unit"], "pips");
    let ran = data(
        &tool(
            &state,
            &full,
            "stats_saved",
            json!({ "action": "run", "name": "london_open_volatility" }),
        )
        .await,
    );
    assert_eq!(ran["saved"], "london_open_volatility");
    assert_eq!(ran["groups"], inline["groups"], "{ran}");
    let missing = tool(
        &state,
        &full,
        "stats_saved",
        json!({ "action": "run", "name": "nope" }),
    )
    .await;
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    let backwards = tool(
        &state,
        &full,
        "stats_saved",
        json!({
            "action": "save",
            "name": "backwards",
            "query": {
                "symbols": ["EURUSD"],
                "from": "2026-03-24",
                "to": "2026-03-23",
                "group_by": "clock_hour",
                "metric": "range"
            }
        }),
    )
    .await;
    assert_eq!(backwards["result"]["isError"], true, "{backwards}");
    assert!(backwards["result"]["content"][0]["text"]
        .as_str()
        .expect("text")
        .contains("`to` must be after `from`"));
    let removed = data(
        &tool(
            &state,
            &full,
            "stats_saved",
            json!({ "action": "remove", "name": "london_open_volatility" }),
        )
        .await,
    );
    assert_eq!(removed["removed"], "london_open_volatility");
    let listed = data(&tool(&state, &full, "stats_saved", json!({ "action": "list" })).await);
    assert_eq!(listed["saved"], json!([]));

    // The read token may describe but not define.
    let refused_define = mcp(
        &state,
        &read,
        rpc(
            37,
            "tools/call",
            json!({ "name": "metric_define", "arguments": { "name": "x", "metric": "range" } }),
        ),
    )
    .await;
    assert_eq!(refused_define["error"]["code"], -32001, "{refused_define}");

    let attachment = tool(&state, &full, "attachment_get", json!({ "id": "a-1" })).await;
    assert_eq!(
        attachment["result"]["content"][0]["type"], "image",
        "{attachment}"
    );
    assert_eq!(attachment["result"]["content"][0]["mimeType"], "image/png");
    assert_eq!(
        attachment["result"]["content"][0]["data"],
        "iVBORw0KGgpub3QgcmVhbGx5IGEgcG5n"
    );

    let calendar = data(
        &tool(
            &state,
            &full,
            "calendar_events",
            json!({ "from": FROM, "to": FROM + 86_400 }),
        )
        .await,
    );
    assert_eq!(
        calendar["events"][0]["title"], "Nonfarm Payrolls",
        "{calendar}"
    );

    // Arguments are checked against the tool's input schema before execution:
    // an enum value outside the schema is refused and nothing is written.
    let bad_kind = tool(
        &state,
        &full,
        "alerts_create",
        json!({ "symbol": "EURUSD", "price": 1.1, "kind": "trendline" }),
    )
    .await;
    assert_eq!(bad_kind["result"]["isError"], true, "{bad_kind}");
    assert!(
        bad_kind["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("kind"),
        "{bad_kind}"
    );

    // Alerts: create, list, delete, list again.
    let created = data(
        &tool(
            &state,
            &full,
            "alerts_create",
            json!({ "symbol": "EURUSD", "price": 1.105, "message": "above" }),
        )
        .await,
    );
    let id = created["id"].as_str().expect("id").to_owned();
    let armed = data(&tool(&state, &full, "alerts_list", json!({ "symbol": "EURUSD" })).await);
    assert_eq!(
        armed["alerts"].as_array().expect("alerts").len(),
        1,
        "{armed}"
    );
    assert_eq!(armed["alerts"][0]["id"], id.as_str());
    let deleted = data(
        &tool(
            &state,
            &full,
            "alerts_delete",
            json!({ "symbol": "EURUSD", "id": id }),
        )
        .await,
    );
    assert_eq!(deleted["deleted"], true);
    let empty = data(&tool(&state, &full, "alerts_list", json!({})).await);
    assert!(empty["alerts"].as_array().expect("alerts").is_empty());

    // Scope: a `read` token is refused on a journal tool, with the scope named.
    let refused = tool(&state, &read, "journal_get", json!({ "id": "t-1" })).await;
    assert_eq!(refused["error"]["code"], -32001, "{refused}");
    assert_eq!(refused["error"]["data"]["scope"], "journal");
    let refused_write = tool(
        &state,
        &read,
        "alerts_create",
        json!({ "symbol": "EURUSD", "price": 1.1 }),
    )
    .await;
    assert_eq!(refused_write["error"]["data"]["scope"], "journal");

    // An unknown tool and a bad argument are invalid-params errors.
    assert_eq!(
        tool(&state, &full, "drop_database", json!({})).await["error"]["code"],
        -32602
    );
    let missing = tool(&state, &full, "candles_get", json!({ "symbol": "EURUSD" })).await;
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    assert!(missing["result"]["content"][0]["text"]
        .as_str()
        .expect("text")
        .contains("`from`"));

    // Caps: a full day of M1 rows is trimmed and says so.
    let capped = tool(
        &state,
        &full,
        "candles_get",
        json!({ "symbol": "EURUSD", "from": FROM, "to": FROM + 86_400 }),
    )
    .await;
    let text = capped["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.len() <= ocd::mcp::CAP_BYTES, "{} bytes", text.len());
    let payload: Value = serde_json::from_str(text).expect("json");
    assert_eq!(payload["truncated"], true);
    assert!(payload["rows"].as_array().expect("rows").len() < DAY_BARS);

    // 51.2 — resources: templates and the list are scope-filtered.
    let templates = mcp(
        &state,
        &full,
        rpc(20, "resources/templates/list", json!({})),
    )
    .await;
    let template_uris = |payload: &Value| -> Vec<String> {
        payload["result"]["resourceTemplates"]
            .as_array()
            .expect("templates")
            .iter()
            .filter_map(|row| row["uriTemplate"].as_str().map(str::to_owned))
            .collect()
    };
    let full_templates = template_uris(&templates);
    assert!(full_templates.contains(&"ocd://journal/trade/{id}".to_owned()));
    assert!(full_templates.contains(&"ocd://account/{id}/equity".to_owned()));
    let read_templates = mcp(
        &state,
        &read,
        rpc(21, "resources/templates/list", json!({})),
    )
    .await;
    let read_template_uris = template_uris(&read_templates);
    assert!(!read_template_uris.contains(&"ocd://journal/trade/{id}".to_owned()));
    // The equity record is the lab equity tool's data, so it takes `journal`.
    assert!(!read_template_uris.contains(&"ocd://account/{id}/equity".to_owned()));

    let listed = mcp(&state, &full, rpc(22, "resources/list", json!({}))).await;
    let uris = |payload: &Value| -> Vec<String> {
        payload["result"]["resources"]
            .as_array()
            .expect("resources")
            .iter()
            .filter_map(|row| row["uri"].as_str().map(str::to_owned))
            .collect()
    };
    let full_uris = uris(&listed);
    assert!(full_uris.contains(&"ocd://strategy/rules".to_owned()));
    assert!(full_uris.contains(&"ocd://journal/trade/t-1".to_owned()));
    let read_uris = uris(&mcp(&state, &read, rpc(23, "resources/list", json!({}))).await);
    assert!(read_uris.contains(&"ocd://strategy/rules".to_owned()));
    assert!(!read_uris.contains(&"ocd://journal/trade/t-1".to_owned()));

    // Reading a trade renders the same page the HTTP route does.
    let trade = mcp(
        &state,
        &full,
        rpc(
            24,
            "resources/read",
            json!({ "uri": "ocd://journal/trade/t-1" }),
        ),
    )
    .await;
    let trade_text = trade["result"]["contents"][0]["text"]
        .as_str()
        .expect("contents");
    let trade_json: Value = serde_json::from_str(trade_text).expect("trade json");
    assert_eq!(trade_json["id"], "t-1", "{trade_json}");
    assert_eq!(trade_json["attachments"][0]["id"], "a-1", "{trade_json}");

    // The strategy file is markdown, and a read token cannot open a journal
    // URI (the scope is named, exactly as for a tool).
    let strategy = mcp(
        &state,
        &full,
        rpc(
            25,
            "resources/read",
            json!({ "uri": "ocd://strategy/rules" }),
        ),
    )
    .await;
    assert_eq!(
        strategy["result"]["contents"][0]["mimeType"],
        "text/markdown"
    );
    let refused = mcp(
        &state,
        &read,
        rpc(
            26,
            "resources/read",
            json!({ "uri": "ocd://journal/trade/t-1" }),
        ),
    )
    .await;
    assert_eq!(refused["error"]["code"], -32001, "{refused}");
    assert_eq!(refused["error"]["data"]["scope"], "journal");
    assert_eq!(
        mcp(
            &state,
            &full,
            rpc(27, "resources/read", json!({ "uri": "ocd://nothing" }))
        )
        .await["error"]["code"],
        -32602
    );

    // An oversize markdown resource is cut with a marker, never silently.
    let long = "x".repeat(120_000);
    let long_owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO kv (user_id, key, value, rev, updated_at) VALUES (?, 'oc_strategy_rules', ?, 1, 0)",
    )
    .bind(long_owner)
    .bind(&long)
    .execute(&state.pool)
    .await
    .expect("long strategy");
    let cut = mcp(
        &state,
        &full,
        rpc(
            28,
            "resources/read",
            json!({ "uri": "ocd://strategy/rules" }),
        ),
    )
    .await;
    let cut_text = cut["result"]["contents"][0]["text"]
        .as_str()
        .expect("contents");
    assert!(
        cut_text.len() <= ocd::mcp::CAP_BYTES + 128,
        "{}",
        cut_text.len()
    );
    assert!(cut_text.contains("[truncated:"), "{}", &cut_text[..80]);

    // 51.3 — prompts: a list filtered by scope, one validated user message,
    // and a prompt that loads its SDK doc as a resource.
    let prompts = mcp(&state, &full, rpc(30, "prompts/list", json!({}))).await;
    let names = |payload: &Value| -> Vec<String> {
        payload["result"]["prompts"]
            .as_array()
            .expect("prompts")
            .iter()
            .filter_map(|row| row["name"].as_str().map(str::to_owned))
            .collect()
    };
    let full_prompts = names(&prompts);
    assert_eq!(full_prompts.len(), 6, "{prompts}");
    assert!(full_prompts.contains(&"review_trade".to_owned()));
    let read_prompts = names(&mcp(&state, &read, rpc(31, "prompts/list", json!({}))).await);
    assert_eq!(read_prompts, vec!["session_stats", "build_indicator"]);

    let reviewed = mcp(
        &state,
        &full,
        rpc(
            32,
            "prompts/get",
            json!({ "name": "review_trade", "arguments": { "trade_id": "t-1" } }),
        ),
    )
    .await;
    let messages = reviewed["result"]["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"]["type"], "text");
    let text = messages[0]["content"]["text"].as_str().expect("text");
    assert!(text.contains("ocd://journal/trade/t-1"), "{text}");
    assert!(text.contains("journal_stats"), "{text}");

    // A prompt above the token's scope is refused, and a missing argument
    // names itself.
    let refused_prompt = mcp(
        &state,
        &read,
        rpc(
            33,
            "prompts/get",
            json!({ "name": "review_trade", "arguments": { "trade_id": "t-1" } }),
        ),
    )
    .await;
    assert_eq!(refused_prompt["error"]["code"], -32001, "{refused_prompt}");
    assert_eq!(refused_prompt["error"]["data"]["scope"], "journal");
    let no_arg = mcp(
        &state,
        &full,
        rpc(
            34,
            "prompts/get",
            json!({ "name": "review_trade", "arguments": {} }),
        ),
    )
    .await;
    assert_eq!(no_arg["error"]["code"], -32602, "{no_arg}");
    assert!(no_arg["error"]["message"]
        .as_str()
        .expect("message")
        .contains("trade_id"));

    // The indicator prompt points at the SDK document, which reads back as
    // markdown through the resource route.
    let built = mcp(
        &state,
        &read,
        rpc(
            35,
            "prompts/get",
            json!({ "name": "build_indicator", "arguments": { "idea": "session VWAP" } }),
        ),
    )
    .await;
    let built_text = built["result"]["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(
        built_text.contains("ocd://docs/indicator-sdk"),
        "{built_text}"
    );
    let sdk = mcp(
        &state,
        &read,
        rpc(
            36,
            "resources/read",
            json!({ "uri": "ocd://docs/indicator-sdk" }),
        ),
    )
    .await;
    assert_eq!(sdk["result"]["contents"][0]["mimeType"], "text/markdown");
    let sdk_text = sdk["result"]["contents"][0]["text"].as_str().expect("text");
    assert!(sdk_text.contains("INDICATOR_PLUGINS"), "{sdk_text}");
    assert!(sdk_text.contains("compute"), "{sdk_text}");

    // 51.2 — a subscribed client gets exactly one update per change. The GET
    // response's body is read incrementally, so this is the real SSE route
    // without a socket or a streaming HTTP client.
    let stream = call(&state, request(Method::GET, "/mcp", None, Some(&full))).await;
    assert_eq!(stream.status(), StatusCode::OK);
    let mut events = stream.into_body().into_data_stream();
    let subscribed = mcp(
        &state,
        &full,
        rpc(
            29,
            "resources/subscribe",
            json!({ "uri": "ocd://strategy/rules" }),
        ),
    )
    .await;
    assert_eq!(subscribed["result"], json!({}), "{subscribed}");
    let changed = call(
        &state,
        request(
            Method::PUT,
            "/api/kv/oc_strategy_rules",
            Some(json!({ "value": "one change", "baseRev": 1 })),
            Some(&full),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    let mut update = None;
    for _ in 0..10 {
        let chunk = timeout(Duration::from_secs(5), events.next())
            .await
            .expect("one update")
            .expect("stream open")
            .expect("chunk");
        let text = String::from_utf8_lossy(&chunk).into_owned();
        if text.contains("notifications/resources/updated") {
            update = Some(text);
            break;
        }
    }
    let update = update.expect("resources/updated");
    assert!(update.contains("ocd://strategy/rules"), "{update}");
    // One change, one event: nothing follows within half a second.
    if let Ok(Some(Ok(chunk))) = timeout(Duration::from_millis(500), events.next()).await {
        assert!(
            !String::from_utf8_lossy(&chunk).contains("notifications/resources/updated"),
            "duplicate update"
        );
    }
    // Deleting an object changes the list too: `list_changed` reaches a
    // client that subscribed to anything.
    let removed = call(
        &state,
        request(Method::DELETE, "/api/journal/trades/t-1", None, Some(&full)),
    )
    .await;
    assert_eq!(removed.status(), StatusCode::OK);
    let mut listed = None;
    for _ in 0..10 {
        let chunk = timeout(Duration::from_secs(5), events.next())
            .await
            .expect("list_changed")
            .expect("stream open")
            .expect("chunk");
        let text = String::from_utf8_lossy(&chunk).into_owned();
        if text.contains("notifications/resources/list_changed") {
            listed = Some(text);
            break;
        }
    }
    assert!(listed.is_some(), "list_changed");

    // Audit: the call is stamped with the agent id (51.5).
    let assistant: String =
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'assistant'")
            .fetch_one(&state.pool)
            .await
            .expect("token id");
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT actor, action, result FROM audit WHERE action = 'mcp.call' ORDER BY ts, id",
    )
    .fetch_all(&state.pool)
    .await
    .expect("audit rows");
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .any(|(actor, _, _)| actor == &format!("agent:{assistant}")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|(_, _, result)| result == "error"),
        "{rows:?}"
    );

    let audit_total: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM audit WHERE detail_json LIKE '%\"tool\":\"stats_query\"%'",
    )
    .fetch_one(&state.pool)
    .await
    .expect("audit detail");
    assert!(audit_total.0 >= 1);

    // 51.5 — every token is an agent: a kind, the accounts it may see, a daily
    // quota and a rate limit, all carried in the audit row by agent id.
    let accounts_owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, created_at, user_id) VALUES \
         ('a-1', 'FTMO A', 'ctrader', 'demo', 0, ?), ('a-2', 'FTMO B', 'ctrader', 'demo', 0, ?)",
    )
    .bind(accounts_owner)
    .bind(accounts_owner)
    .execute(&state.pool)
    .await
    .expect("accounts");
    for (id, account) in [("t-a1", "a-1"), ("t-a2", "a-2")] {
        sqlx::query(
            "INSERT INTO trades (id, account_id, symbol, side, opened_at, closed_at, status, \
             tick_size, lots_total, entry_avg, exit_avg, gross, net, source, created_at, \
             updated_at, user_id) VALUES (?, ?, 'EURUSD', 'buy', ?, ?, 'closed', '0.0001', 1.0, \
             11000, 11010, 10, 10, 'manual', ?, ?, ?)",
        )
        .bind(id)
        .bind(account)
        .bind(FROM)
        .bind(FROM + 600)
        .bind(FROM)
        .bind(FROM)
        .bind(accounts_owner)
        .execute(&state.pool)
        .await
        .expect("account trade");
    }

    let restricted = mint_with(
        &state,
        "restricted",
        json!(["read", "journal"]),
        json!({ "kind": "strategy", "allowedAccounts": ["a-1"] }),
    )
    .await;
    let search = data(&tool(&state, &restricted, "journal_search", json!({})).await);
    let ids: Vec<&str> = search["trades"]
        .as_array()
        .expect("trades")
        .iter()
        .filter_map(|trade| trade["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["t-a1"], "{search}");
    let grouped = data(
        &tool(
            &state,
            &restricted,
            "journal_stats",
            json!({ "groupBy": "account" }),
        )
        .await,
    );
    let keys: Vec<&str> = grouped["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .filter_map(|group| group["key"].as_str())
        .collect();
    assert_eq!(keys, vec!["a-1"], "{grouped}");
    let hidden_trade = tool(&state, &restricted, "journal_get", json!({ "id": "t-a2" })).await;
    assert_eq!(hidden_trade["result"]["isError"], true, "{hidden_trade}");
    assert!(
        hidden_trade["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("not_found"),
        "{hidden_trade}"
    );

    // The same rule applies to resources: the list and both forms of read.
    let listed = mcp(&state, &restricted, rpc(40, "resources/list", json!({}))).await;
    let account_uris: Vec<String> = listed["result"]["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|resource| resource["uri"].as_str())
        .filter(|uri| uri.starts_with("ocd://account/"))
        .map(str::to_owned)
        .collect();
    assert_eq!(account_uris, vec!["ocd://account/a-1"], "{listed}");
    let hidden_account = mcp(
        &state,
        &restricted,
        rpc(41, "resources/read", json!({ "uri": "ocd://account/a-2" })),
    )
    .await;
    assert!(hidden_account.get("error").is_some(), "{hidden_account}");
    let hidden_equity = mcp(
        &state,
        &restricted,
        rpc(
            42,
            "resources/read",
            json!({ "uri": "ocd://account/a-2/equity" }),
        ),
    )
    .await;
    assert!(hidden_equity.get("error").is_some(), "{hidden_equity}");
    let hidden_resource = mcp(
        &state,
        &restricted,
        rpc(
            43,
            "resources/read",
            json!({ "uri": "ocd://journal/trade/t-a2" }),
        ),
    )
    .await;
    assert!(hidden_resource.get("error").is_some(), "{hidden_resource}");
    // `not_found` (-32002), not some unrelated failure: the check ran and said
    // "no such trade" instead of "internal".
    assert_eq!(
        hidden_resource["error"]["code"], -32002,
        "{hidden_resource}"
    );
    // Subscriptions are held to the same rule.
    let hidden_subscribe = mcp(
        &state,
        &restricted,
        rpc(
            48,
            "resources/subscribe",
            json!({ "uri": "ocd://account/a-2/equity" }),
        ),
    )
    .await;
    assert!(
        hidden_subscribe.get("error").is_some(),
        "{hidden_subscribe}"
    );

    // `/api` serves account data without an allowlist, so an account-restricted
    // agent is refused there; only the MCP surface can enforce its list.
    let api = call(
        &state,
        request(Method::GET, "/api/journal/trades", None, Some(&restricted)),
    )
    .await;
    assert_eq!(api.status(), StatusCode::FORBIDDEN, "/api as restricted");
    let audit_api = call(
        &state,
        request(Method::GET, "/api/audit", None, Some(&restricted)),
    )
    .await;
    assert_eq!(audit_api.status(), StatusCode::FORBIDDEN, "/api/audit");
    let audit_full = call(
        &state,
        request(Method::GET, "/api/audit", None, Some(&full)),
    )
    .await;
    assert_eq!(audit_full.status(), StatusCode::FORBIDDEN, "{audit_full:?}");

    // A default (unrestricted) agent still cannot read another token's lab.
    let maker = mint(&state, "maker", json!(["read", "journal", "trade"])).await;
    let made = data(
        &tool(
            &state,
            &maker,
            "lab_create",
            json!({
                "label": "Maker lab",
                "startingBalance": 10000.0,
                "costModel": {
                    "commissionPerLot": 7.0,
                    "slippagePips": 0.3,
                    "spreadPips": 1.2
                },
                "limits": { "maxLots": 1.0 }
            }),
        )
        .await,
    );
    let lab = made["id"].as_str().expect("lab id").to_owned();
    let foreign_lab = mcp(
        &state,
        &full,
        rpc(
            49,
            "resources/read",
            json!({ "uri": format!("ocd://lab/{lab}/report") }),
        ),
    )
    .await;
    assert!(foreign_lab.get("error").is_some(), "{foreign_lab}");
    let all_resources = mcp(&state, &full, rpc(50, "resources/list", json!({}))).await;
    let named: Vec<&str> = all_resources["result"]["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|resource| resource["uri"].as_str())
        .collect();
    assert!(
        !named.iter().any(|uri| uri.contains(&lab)),
        "a foreign lab leaked into the list: {all_resources}"
    );

    // The daily quota: the third call is refused, and the refusal is audited.
    let quota = mint_with(&state, "quota", json!(["read"]), json!({ "dailyQuota": 2 })).await;
    for _ in 0..2 {
        let allowed = tool(&state, &quota, "sessions_list", json!({})).await;
        assert_eq!(allowed["result"]["isError"], false, "{allowed}");
    }
    let over = tool(&state, &quota, "sessions_list", json!({})).await;
    assert_eq!(over["result"]["isError"], true, "{over}");
    assert!(
        over["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("quota_exhausted"),
        "{over}"
    );
    // The quota covers every method, not just `tools/call`.
    let over_resource = mcp(&state, &quota, rpc(51, "resources/list", json!({}))).await;
    assert!(over_resource.get("error").is_some(), "{over_resource}");
    assert_eq!(
        over_resource["error"]["data"]["code"], "quota_exhausted",
        "{over_resource}"
    );
    let quota_id: String = sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'quota'")
        .fetch_one(&state.pool)
        .await
        .expect("quota id");
    let refused: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE actor = ? AND result = 'refused'")
            .bind(format!("agent:{quota_id}"))
            .fetch_one(&state.pool)
            .await
            .expect("refusal rows");
    assert_eq!(refused, 2);

    // The per-minute limit keeps its own counter next to the quota.
    let quick = mint_with(
        &state,
        "quick",
        json!(["read"]),
        json!({ "rateLimitPerMinute": 1 }),
    )
    .await;
    let first = tool(&state, &quick, "sessions_list", json!({})).await;
    assert_eq!(first["result"]["isError"], false, "{first}");
    let second = tool(&state, &quick, "sessions_list", json!({})).await;
    assert_eq!(second["result"]["isError"], true, "{second}");
    assert!(second["result"]["content"][0]["text"]
        .as_str()
        .expect("text")
        .contains("rate_limited"));

    // Revocation is effective on the very next request.
    let doomed = mint(&state, "doomed", json!(["read"])).await;
    let doomed_id: String = sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'doomed'")
        .fetch_one(&state.pool)
        .await
        .expect("doomed id");
    let cookie = login(&state).await;
    let revoked = call(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/api-tokens/{doomed_id}"))
            .header(header::COOKIE, format!("ocd_session={cookie}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::OK);
    let after = call(
        &state,
        request(
            Method::POST,
            "/mcp",
            Some(rpc(44, "tools/list", json!({}))),
            Some(&doomed),
        ),
    )
    .await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);

    // A revoked token's open resource stream ends and its subscriptions are
    // gone: no notification can reach it after the session that minted it is
    // gone.
    let streamed = mint(&state, "streamed", json!(["read", "journal"])).await;
    let streamed_id: String =
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'streamed'")
            .fetch_one(&state.pool)
            .await
            .expect("streamed id");
    let stream = call(&state, request(Method::GET, "/mcp", None, Some(&streamed))).await;
    assert_eq!(stream.status(), StatusCode::OK);
    let mut stream_events = stream.into_body().into_data_stream();
    let subscribed = mcp(
        &state,
        &streamed,
        rpc(
            52,
            "resources/subscribe",
            json!({ "uri": "ocd://strategy/rules" }),
        ),
    )
    .await;
    assert_eq!(subscribed["result"], json!({}), "{subscribed}");
    let cookie = login(&state).await;
    let revoked_stream = call(
        &state,
        Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/api-tokens/{streamed_id}"))
            .header(header::COOKIE, format!("ocd_session={cookie}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(revoked_stream.status(), StatusCode::OK);
    let ended = timeout(Duration::from_secs(2), stream_events.next())
        .await
        .expect("the stream must close when its token is revoked");
    assert!(
        ended.is_none(),
        "a revoked token kept its stream: {ended:?}"
    );

    // A legacy token without a user id acts for the owner, so its drawings are
    // stored under the owner's id (the id the UI reads), never under NULL.
    let legacy = mint(&state, "legacy", json!(["read", "journal"])).await;
    sqlx::query("UPDATE api_tokens SET user_id = NULL WHERE label = 'legacy'")
        .execute(&state.pool)
        .await
        .expect("legacy token");
    let created = data(
        &tool(
            &state,
            &legacy,
            "alerts_create",
            json!({ "symbol": "EURUSD", "price": 1.2, "message": "legacy" }),
        )
        .await,
    );
    let legacy_id = created["id"].as_str().expect("legacy alert id").to_owned();
    let stored: (Option<i64>,) =
        sqlx::query_as("SELECT user_id FROM kv WHERE key = 'oc_drawings_EURUSD' AND deleted = 0")
            .fetch_one(&state.pool)
            .await
            .expect("drawing row");
    assert_eq!(
        stored.0,
        Some(accounts_owner),
        "legacy drawings must be stored under the owner"
    );
    let deleted = data(
        &tool(
            &state,
            &legacy,
            "alerts_delete",
            json!({ "symbol": "EURUSD", "id": legacy_id }),
        )
        .await,
    );
    assert_eq!(deleted["deleted"], true);

    std::env::remove_var("OCD_DATA_DIR");
    let _ = std::fs::remove_dir_all(root);
}

//! 51.8 — MCP conformance: the real server on a bound socket, every tool,
//! resource and prompt driven by a scripted client, schemas checked against
//! the registry, and the per-tool size report regenerated.
//!
//! One test function on purpose: `OCD_DATA_DIR` is process-wide and the
//! attachment tool reads a file under it (same reason as `tests/mcp.rs`).
//! Setup requests go through the router with `oneshot`; every MCP request goes
//! over TCP, because that is the transport this test proves.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    app,
    archive::{Archive, Candle},
    capabilities::{self, Capability, Effect},
    db, mcp_prompts,
    oanda::{CandleRequest, Instrument, Symbol},
    pricing::BoxFuture,
    source::{MarketSource, SourceId},
    AppState,
};
use serde_json::{json, Value};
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
    assert_eq!(response.status(), StatusCode::OK);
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

/// Login, unlock and mint one token. Returns its plaintext and its id.
async fn mint(state: &AppState, label: &str, scopes: Value) -> (String, String) {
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
    let mut minted = json!({ "label": label, "scopes": scopes });
    if scopes
        .as_array()
        .is_some_and(|list| list.iter().any(|scope| scope == "trade"))
    {
        // A `trade` token needs a lot cap and a symbol list.
        minted["maxLots"] = json!(1.0);
        minted["symbols"] = json!(["EURUSD"]);
    }
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/api-tokens")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("ocd_session={cookie}; ocd_trading={trading}"),
        )
        .body(Body::from(minted.to_string()))
        .expect("request");
    let payload = body(call(state, request).await).await;
    let token = payload["token"]
        .as_str()
        .unwrap_or_else(|| panic!("mint failed: {payload}"))
        .to_owned();
    let id = payload["tokenInfo"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("mint failed: {payload}"))
        .to_owned();
    (token, id)
}

/// The paper account the order tools trade on.
async fn paper_account(state: &AppState) -> String {
    let cookie = login(state).await;
    let created = session_call(
        state,
        "/api/accounts",
        json!({
            "label": "Conformance paper",
            "platform": "paper",
            "mode": "demo",
            "startingBalance": 10_000.0,
            "currency": "USD",
            "accounting": "hedging"
        }),
        &cookie,
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK);
    let created = body(created).await;
    created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("account create failed: {created}"))
        .to_owned()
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

/// The fixture database: one day of M1 bars, one calendar event, one journal
/// trade with a note and a tag, and one attachment file.
async fn fixture() -> (AppState, PathBuf) {
    let root = PathBuf::from("/tmp/opencode/ocd-mcp-conformance");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shots")).expect("data dir");
    std::env::set_var("OCD_DATA_DIR", &root);
    // The experiment records live in their own git repository (56.8/56.11).
    std::env::set_var("OCD_LAB_DIR", root.join("lab"));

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
            quote_currency: String::new(),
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

/// The scripted MCP client: every request is a real POST to the bound socket.
struct Mcp {
    client: reqwest::Client,
    url: String,
    token: String,
}

impl Mcp {
    fn new(addr: SocketAddr, token: &str) -> Self {
        Self {
            client: reqwest::Client::new(),
            url: format!("http://{addr}/mcp"),
            token: token.to_owned(),
        }
    }

    /// One JSON-RPC request, unparsed: the unknown-tool check needs the error.
    async fn raw(&self, method: &str, params: Value) -> Value {
        let payload = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let response = self
            .client
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(&payload)
            .send()
            .await
            .expect("mcp request");
        assert_eq!(response.status().as_u16(), 200, "{method}");
        response.json::<Value>().await.expect("mcp reply")
    }

    /// The same, requiring a result and no JSON-RPC error.
    async fn rpc(&self, method: &str, params: Value) -> Value {
        let value = self.raw(method, params).await;
        assert!(value.get("error").is_none(), "{method}: {value}");
        assert!(value.get("result").is_some(), "{method}: {value}");
        value
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> Value {
        let value = self
            .rpc(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_ne!(value["result"]["isError"], json!(true), "{name}: {value}");
        value
    }
}

/// The first text block of a tool result.
fn text_of(response: &Value) -> Option<&str> {
    response["result"]["content"]
        .as_array()?
        .iter()
        .find_map(|item| item["text"].as_str())
}

fn id_of(response: &Value, what: &str) -> String {
    let text = text_of(response).unwrap_or_else(|| panic!("{what}: no text: {response}"));
    let value: Value = serde_json::from_str(text).unwrap_or_else(|error| panic!("{what}: {error}"));
    value["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{what}: no id: {value}"))
        .to_owned()
}

/// The payload a client reads: text blocks plus image data, in bytes.
fn reply_bytes(response: &Value) -> usize {
    response["result"]["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| match item["type"].as_str() {
                    Some("image") => item["data"].as_str().unwrap_or_default().len(),
                    _ => item["text"].as_str().unwrap_or_default().len(),
                })
                .sum()
        })
        .unwrap_or(0)
}

#[derive(Default)]
struct Ids {
    account: String,
    draft: String,
    alert: String,
    lab: String,
    job: String,
    run_a: String,
    run_b: String,
    script: String,
}

/// The same mapping `mcp::listed` builds, so a drift in either is a failure.
/// The list carries no `outputSchema` (51.1: replies are content blocks), so
/// the row's own builder is checked separately.
fn listed(capability: &Capability) -> Value {
    json!({
        "name": capability.name,
        "title": capability.title,
        "description": capability.summary,
        "inputSchema": (capability.input_schema)(),
        "annotations": {
            "title": capability.title,
            "readOnlyHint": capability.effect == Effect::ReadOnly,
            "destructiveHint": capability.destructive,
            "idempotentHint": capability.idempotent,
            "openWorldHint": false,
        },
    })
}

fn window() -> Value {
    json!({
        "symbols": ["EURUSD"],
        "from": "2026-03-23",
        "to": "2026-03-24",
        "timezone": "Europe/London",
        "group_by": "clock_hour",
        "metric": "range",
        "unit": "pips"
    })
}

/// The scripted arguments of one tool, over the fixture.
fn args_for(name: &str, ids: &Ids) -> Value {
    match name {
        "stats_query" => window(),
        "stats_describe" | "sessions_list" | "archive_status" | "journal_search"
        | "journal_stats" | "alerts_list" | "lab_list" | "ui_state" | "ui_screenshot" => {
            json!({})
        }
        "ui_command" => json!({
            "command": "chart.symbol",
            "params": { "symbol": "GBPUSD" }
        }),
        "metric_define" => json!({
            "name": "conformance_range",
            "description": "Mean range in pips",
            "metric": "range",
            "unit": "pips",
            "aggregates": ["mean"]
        }),
        "stats_saved" => json!({
            "action": "save",
            "name": "conformance_window",
            "description": "Clock-hour range",
            "query": window()
        }),
        "candles_get" => json!({ "symbol": "EURUSD", "from": FROM, "to": FROM + 3_600 }),
        "symbols_search" => json!({ "query": "eur" }),
        "journal_get" => json!({ "id": "t-1" }),
        "attachment_get" => json!({ "id": "a-1" }),
        "calendar_events" => json!({ "from": FROM, "to": FROM + 86_400 }),
        "alerts_create" => json!({
            "symbol": "EURUSD",
            "price": 1.105,
            "message": "conformance above"
        }),
        "alerts_delete" => json!({ "symbol": "EURUSD", "id": ids.alert }),
        "order_propose" => json!({
            "accountId": ids.account,
            "symbol": "EURUSD",
            "side": "buy",
            "lots": 0.1,
            "note": "conformance"
        }),
        "order_confirm" | "order_cancel_draft" => json!({ "id": ids.draft }),
        "order_execute" => json!({
            "accountId": ids.account,
            "symbol": "EURUSD",
            "side": "buy",
            "lots": 0.1,
            "idempotencyKey": "conformance-market"
        }),
        "backtest_run" => json!({
            "source": "strategy({ id: 'conformance', name: 'conformance' });",
            "config": {
                "symbol": "EURUSD",
                "steps": [
                    { "time": FROM, "open": 1.1, "high": 1.101, "low": 1.099, "close": 1.1, "volume": 1 },
                    { "time": FROM + 60, "open": 1.1, "high": 1.101, "low": 1.099, "close": 1.1, "volume": 1 }
                ],
                "spec": { "tickSize": 0.0001, "contractSize": 100000.0 },
                "seed": 1
            }
        }),
        "backtest_status" => json!({ "id": ids.job.clone() }),
        "backtest_report" => json!({ "id": ids.run_a.clone() }),
        "experiments_list" => json!({}),
        "experiments_compare" => json!({ "ids": [ids.run_a.clone(), ids.run_b.clone()] }),
        "lab_create" => json!({ "label": "Conformance run", "startingBalance": 10_000.0 }),
        "lab_get" | "lab_stats" | "lab_equity" | "lab_clone" => json!({ "id": ids.lab }),
        "lab_finish" => json!({ "id": ids.lab, "note": "conformance run over" }),
        "script_list" => json!({}),
        "script_create" => json!({
            "name": "conformance script",
            "kind": "indicator",
            "source": "indicator({});",
            "message": "conformance"
        }),
        "script_get" => json!({ "id": ids.script }),
        "script_save_version" => json!({
            "id": ids.script,
            "source": "indicator({ name: 'changed' });",
            "parent": 1,
            "message": "conformance change"
        }),
        "script_restore" => json!({
            "id": ids.script,
            "number": 1,
            "parent": 2,
            "message": "conformance restore"
        }),
        "script_rename" => json!({ "id": ids.script, "name": "conformance renamed" }),
        "script_delete" => json!({ "id": ids.script }),
        other => panic!("no scripted arguments for {other}"),
    }
}

/// The arguments each prompt needs; `mcp_prompts::all()` names them.
fn prompt_args(name: &str, ids: &Ids) -> Value {
    match name {
        "review_trade" => json!({ "trade_id": "t-1" }),
        "weekly_review" | "explain_loss_streak" => json!({}),
        "session_stats" => json!({
            "symbol": "EURUSD",
            "from": "2026-03-23",
            "to": "2026-03-24"
        }),
        "build_indicator" => json!({ "idea": "session VWAP" }),
        "lab_report" => json!({ "lab_id": ids.lab }),
        other => panic!("no scripted arguments for prompt {other}"),
    }
}

#[tokio::test]
async fn every_capability_resource_and_prompt_answers_over_the_real_transport() {
    let (state, root) = fixture().await;
    set_pin(&state).await;
    let account = paper_account(&state).await;
    let (token, token_id) = mint(
        &state,
        "conformance",
        json!(["read", "journal", "trade", "ui"]),
    )
    .await;

    // 51.9: the three `ui_*` tools relay to a tab. This one answers them, so
    // every registry row can succeed in one run.
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    let (ui_id, mut ui_rx, _) = state.ui().register(Some(owner_id));
    let ui_state_handle = state.clone();
    tokio::spawn(async move {
        while let Some(text) = ui_rx.recv().await {
            let frame: Value = serde_json::from_str(&text).expect("ui frame");
            let reply = match frame["op"].as_str() {
                Some("state") => json!({ "symbol": "EURUSD", "timeframe": "1h" }),
                Some("screenshot") => json!({ "png": "aGk=", "mimeType": "image/png" }),
                _ => json!({ "applied": true }),
            };
            ui_state_handle
                .ui()
                .resolve(
                    ui_id,
                    frame["id"].as_u64().expect("id"),
                    json!({ "ok": true, "result": reply }),
                )
                .await;
        }
    });

    // 51.6: the order tools exist only where the agent has a mode, and `auto`
    // is what lets one call confirm and execute.
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
         VALUES (?, ?, 'auto', '[\"EURUSD\"]', 0, 0)",
    )
    .bind(&token_id)
    .bind(&account)
    .execute(&state.pool)
    .await
    .expect("mode row");
    state.announce(ocd::ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: 1_000,
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let serving = state.clone();
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app(serving).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let mcp = Mcp::new(addr, &token);

    // The handshake every current client opens with.
    let initialized = mcp
        .rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "conformance", "version": "0" }
            }),
        )
        .await;
    assert!(
        initialized["result"]["protocolVersion"]
            .as_str()
            .is_some_and(|version| !version.is_empty()),
        "{initialized}"
    );
    assert!(
        initialized["result"]["serverInfo"]["name"]
            .as_str()
            .is_some_and(|name| !name.is_empty()),
        "{initialized}"
    );

    // Every registry row is listed, once, in the registry's order, with the
    // registry's own title, description, schema and annotations.
    let registry = capabilities::all();
    let listed_tools = mcp.rpc("tools/list", json!({})).await;
    let tools = listed_tools["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools: {listed_tools}"))
        .clone();
    assert_eq!(tools.len(), registry.len(), "{listed_tools}");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let expected: Vec<&str> = registry.iter().map(|row| row.name).collect();
    assert_eq!(names, expected, "{listed_tools}");
    for (tool, capability) in tools.iter().zip(&registry) {
        assert_eq!(*tool, listed(capability), "{}", capability.name);
        assert_eq!(
            (capability.output_schema)()["type"],
            json!("object"),
            "{} has no output schema object",
            capability.name
        );
        // 51.1: no `outputSchema` in `tools/list`; a schema here would require
        // `structuredContent` on every reply.
        assert!(
            tool.get("outputSchema").is_none(),
            "{}: {tool}",
            capability.name
        );
    }
    // 51.6: an `auto` agent on a paper account gets the order tools.
    for name in [
        "order_propose",
        "order_confirm",
        "order_execute",
        "order_cancel_draft",
    ] {
        assert!(names.contains(&name), "{name} missing from {listed_tools}");
    }

    // Every tool, once, with arguments the fixture can answer.
    // Two records for the run report and the comparison; the queue job needs no
    // run, only a submitted id.
    let store = ocd::experiments::Store::from_env();
    let lab_owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    let recorded = ocd::backtest::JobRequest {
        source: "strategy({ id: 'conformance', name: 'conformance' });".to_owned(),
        config: json!({
            "symbol": "EURUSD",
            "seed": 1,
            "spec": { "tickSize": 0.0001, "contractSize": 100_000.0 },
        }),
    };
    let answer = json!({
        "ok": true, "fills": [], "orders": [], "trades": [],
        "account": { "balance": 10_000.0 },
    });
    let run_a = store
        .record(Some(lab_owner), &recorded, &answer)
        .expect("record one");
    let run_b = store
        .record(Some(lab_owner), &recorded, &answer)
        .expect("record two");
    let mut ids = Ids {
        account,
        run_a,
        run_b,
        ..Ids::default()
    };
    let mut sizes: HashMap<&'static str, usize> = HashMap::new();
    for capability in &registry {
        if capability.name == "order_cancel_draft" {
            // `order_confirm` consumed the first draft; a cancel needs a fresh
            // open one.
            let extra = mcp
                .call_tool("order_propose", args_for("order_propose", &ids))
                .await;
            ids.draft = id_of(&extra, "order_propose");
        }
        let response = mcp
            .call_tool(capability.name, args_for(capability.name, &ids))
            .await;
        let bytes = reply_bytes(&response);
        assert!(bytes > 0, "{}: empty reply: {response}", capability.name);
        sizes.insert(capability.name, bytes);
        match capability.name {
            "order_propose" => ids.draft = id_of(&response, "order_propose"),
            "alerts_create" => ids.alert = id_of(&response, "alerts_create"),
            "lab_create" => ids.lab = id_of(&response, "lab_create"),
            "backtest_run" => ids.job = id_of(&response, "backtest_run"),
            "script_create" => ids.script = id_of(&response, "script_create"),
            _ => {}
        }
    }
    // Resources: templates, the list, and every listed URI read back.
    let templates = mcp.rpc("resources/templates/list", json!({})).await;
    assert!(
        !templates["result"]["resourceTemplates"]
            .as_array()
            .unwrap_or_else(|| panic!("templates: {templates}"))
            .is_empty(),
        "{templates}"
    );
    let listed = mcp.rpc("resources/list", json!({})).await;
    let resources = listed["result"]["resources"]
        .as_array()
        .unwrap_or_else(|| panic!("resources: {listed}"))
        .clone();
    assert!(!resources.is_empty(), "{listed}");
    for resource in &resources {
        let uri = resource["uri"].as_str().expect("uri");
        let read = mcp.rpc("resources/read", json!({ "uri": uri })).await;
        let contents = read["result"]["contents"]
            .as_array()
            .unwrap_or_else(|| panic!("{uri}: {read}"));
        assert!(!contents.is_empty(), "{uri}: {read}");
        assert!(
            contents[0]["text"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{uri}: {read}"
        );
    }

    // Prompts: the six names, each built from its own arguments.
    let listed = mcp.rpc("prompts/list", json!({})).await;
    let prompts: Vec<String> = listed["result"]["prompts"]
        .as_array()
        .unwrap_or_else(|| panic!("prompts: {listed}"))
        .iter()
        .filter_map(|prompt| prompt["name"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(prompts.len(), 6, "{listed}");
    let expected: Vec<String> = mcp_prompts::all()
        .iter()
        .map(|prompt| prompt.name.to_owned())
        .collect();
    assert_eq!(prompts, expected, "{listed}");
    for name in &prompts {
        let got = mcp
            .rpc(
                "prompts/get",
                json!({ "name": name, "arguments": prompt_args(name, &ids) }),
            )
            .await;
        let messages = got["result"]["messages"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {got}"));
        assert!(!messages.is_empty(), "{name}: {got}");
    }

    // An unknown tool is invalid params, not a tool result.
    let unknown = mcp
        .raw("tools/call", json!({ "name": "nope", "arguments": {} }))
        .await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");

    // 51.11: the connection page's snippets, sent as plain HTTP. `opencode`
    // and Kilo Code reference the token through `{env:OCD_MCP_TOKEN}`; the
    // exact header map those files carry must reach this server.
    let snippets: Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/ocd/harness-snippets.json"),
        )
        .expect("harness-snippets.json"),
    )
    .expect("harness snippets");
    for id in ["opencode", "kilo"] {
        let harness = snippets["harnesses"]
            .as_array()
            .expect("harnesses")
            .iter()
            .find(|harness| harness["id"] == id)
            .unwrap_or_else(|| panic!("no {id} snippet"));
        let snippet = &harness["snippet"];
        let nested = if id == "opencode" {
            &snippet["mcp"]["servers"]["opencharts"]["headers"]
        } else {
            &snippet["mcp"]["opencharts"]["headers"]
        };
        assert_eq!(nested, &harness["headers"], "{id}: snippet headers drifted");
        let mut request = reqwest::Client::new().post(format!("http://{addr}/mcp"));
        for (name, value) in harness["headers"].as_object().expect("headers") {
            request = request.header(
                name,
                value
                    .as_str()
                    .expect("header value")
                    .replace("{env:OCD_MCP_TOKEN}", &token),
            );
        }
        let response = request
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }))
            .send()
            .await
            .expect("harness request");
        assert_eq!(response.status().as_u16(), 200, "{id}");
        let reply: Value = response.json().await.expect("harness reply");
        assert_eq!(
            reply["result"]["tools"].as_array().map(Vec::len),
            Some(registry.len()),
            "{id}: {reply}"
        );
    }

    // The report: per-tool reply size, no ids, no dates.
    let mut report = String::new();
    report.push_str("# MCP conformance report\n\n");
    report.push_str(
        "Generated by `cargo test -p ocd --test mcp_conformance`: the test starts \
         `ocd::app` on a bound TCP listener and drives every tool, resource and prompt \
         of the MCP surface over real HTTP with a bearer token. One row per tool in \
         `ocd::capabilities::all()`, in registry order; `reply bytes` is the size of \
         the result payload the client receives (text blocks plus image data).\n\n\
         `tokens (estimate)` is `ceil(bytes / 4)`, i.e. `(bytes + 3) / 4`, a lower bound of one token per four \
         bytes. Rust has no tiktoken here, so it is an estimate, not a tokenizer count; \
         the exact counts of 48.4 are not reproduced.\n\n",
    );
    report.push_str("| tool | reply bytes | tokens (estimate) |\n");
    report.push_str("|---|---:|---:|\n");
    let mut total = 0;
    let mut tokens = 0;
    for capability in &registry {
        let bytes = sizes[capability.name];
        total += bytes;
        tokens += bytes.div_ceil(4);
        report.push_str(&format!(
            "| `{}` | {bytes} | {} |\n",
            capability.name,
            bytes.div_ceil(4)
        ));
    }
    report.push_str(&format!("| **total** | {total} | {tokens} |\n"));

    // The report is a checked-in artefact: a size regression has to fail the
    // gate, not silently rewrite the file under it. Regenerate on purpose.
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs");
    let docs = std::fs::canonicalize(&docs).unwrap_or(docs);
    let report_path = docs.join("mcp-conformance.md");
    if std::env::var("UPDATE_MCP_CONFORMANCE").as_deref() == Ok("1") {
        std::fs::write(&report_path, &report).expect("write report");
    } else {
        let committed = std::fs::read_to_string(&report_path).unwrap_or_default();
        assert_eq!(
            committed, report,
            "MCP replies changed; rerun with UPDATE_MCP_CONFORMANCE=1"
        );
    }

    std::env::remove_var("OCD_DATA_DIR");
    std::env::remove_var("OCD_LAB_DIR");
    let _ = std::fs::remove_dir_all(root);
}

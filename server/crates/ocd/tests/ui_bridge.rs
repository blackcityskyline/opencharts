//! 51.9 — the browser side of the MCP surface: `ui_state`, `ui_command` and
//! `ui_screenshot` relay to a connected tab, and a money command passes the
//! same gate as `order_*`.
//!
//! One test on purpose: the helpers are process-wide. The "tab" is a receiver
//! registered on the `UiHub`; the MCP calls go through `oneshot`, which 51.8
//! already proved equals the served router.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: Option<&str>,
    trading: Option<&str>,
    bearer: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let mut cookie = Vec::new();
    if let Some(session) = session {
        cookie.push(format!("ocd_session={session}"));
    }
    if let Some(trading) = trading {
        cookie.push(format!("ocd_trading={trading}"));
    }
    if !cookie.is_empty() {
        builder = builder.header(header::COOKIE, cookie.join("; "));
    }
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))))
        .body(match body {
            Some(value) => Body::from(value.to_string()),
            None => Body::empty(),
        })
        .expect("request")
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("response")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn session_request(method: Method, uri: &str, body: Option<Value>, session: &str) -> Request<Body> {
    request(method, uri, body, Some(session), None, None)
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            None,
            None,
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

async fn set_pin(state: &AppState) {
    let cookie = login(state).await;
    assert_eq!(
        call(
            state,
            session_request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({ "pin": "123456" })),
                &cookie
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
}

async fn unlock(state: &AppState, session: &str) -> String {
    let response = call(
        state,
        session_request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            session,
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
        .strip_prefix("ocd_trading=")
        .expect("cookie name")
        .to_owned()
}

/// The plaintext and the id of a freshly minted token.
async fn mint(
    state: &AppState,
    session: &str,
    trading: &str,
    label: &str,
    scopes: Value,
) -> (String, String) {
    let mut payload = json!({ "label": label, "scopes": scopes });
    if scopes
        .as_array()
        .is_some_and(|list| list.iter().any(|scope| scope == "trade"))
    {
        // 51.8: a `trade` token names its order cap and symbols.
        payload["maxLots"] = json!(0.5);
        payload["symbols"] = json!(["EURUSD"]);
    }
    let response = call(
        state,
        request(
            Method::POST,
            "/api/api-tokens",
            Some(payload),
            Some(session),
            Some(trading),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body(response).await;
    (
        payload["token"].as_str().expect("token").to_owned(),
        payload["tokenInfo"]["id"]
            .as_str()
            .expect("token id")
            .to_owned(),
    )
}

async fn rpc(state: &AppState, token: &str, payload: Value) -> Value {
    let response = call(
        state,
        request(Method::POST, "/mcp", Some(payload), None, None, Some(token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await
}

fn tools_call(name: &str, args: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args },
    })
}

/// The tool result (asserting the call itself did not fail at the RPC level).
async fn tool(state: &AppState, token: &str, name: &str, args: Value) -> Value {
    let reply = rpc(state, token, tools_call(name, args)).await;
    assert!(reply.get("error").is_none(), "{name}: {reply}");
    reply["result"].clone()
}

async fn tool_names(state: &AppState, token: &str) -> Vec<String> {
    let listed = rpc(
        state,
        token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
    listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect()
}

/// The text block of a tool result, parsed back to JSON.
fn data(result: &Value) -> Value {
    result["content"]
        .as_array()
        .and_then(|items| items.iter().find_map(|item| item["text"].as_str()))
        .map(|text| serde_json::from_str(text).expect("json text"))
        .unwrap_or(Value::Null)
}

fn code_of(result: &Value) -> String {
    data(result)["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code: {result}"))
        .to_owned()
}

/// A tab: answers every request and counts what it saw.
async fn fake_tab(
    state: &AppState,
    answer: impl Fn(&Value) -> Value + Send + 'static,
) -> Arc<AtomicUsize> {
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    let (client, mut rx, _last_active) = state.ui().register(Some(owner_id));
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    let state = state.clone();
    tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            let message: Value = serde_json::from_str(&text).expect("ui message");
            counter.fetch_add(1, Ordering::Relaxed);
            state
                .ui()
                .resolve(
                    client,
                    message["id"].as_u64().expect("id"),
                    json!({ "ok": true, "result": answer(&message) }),
                )
                .await;
        }
    });
    seen
}

async fn mode_row(
    state: &AppState,
    token_id: &str,
    account: &str,
    mode: &str,
    max_orders_per_hour: Option<i64>,
) {
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, max_orders_per_hour, \
         created_at, updated_at) VALUES (?, ?, ?, '[\"EURUSD\"]', ?, 0, 0)",
    )
    .bind(token_id)
    .bind(account)
    .bind(mode)
    .bind(max_orders_per_hour)
    .execute(&state.pool)
    .await
    .expect("mode row");
}

async fn account(state: &AppState, session: &str, label: &str, platform: &str) -> String {
    let created = body(
        call(
            state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": label,
                    "platform": platform,
                    "mode": "demo",
                    "startingBalance": 10_000.0,
                    "currency": "USD",
                    "accounting": "hedging"
                })),
                session,
            ),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().expect("account id").to_owned();
    assert_eq!(
        call(
            state,
            session_request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({ "tradingEnabled": true })),
                session,
            ),
        )
        .await
        .status(),
        StatusCode::OK
    );
    id
}

fn ui_money_route(token_id: &str) -> String {
    format!("/api/trading/agents/{token_id}/ui-money")
}

#[tokio::test]
async fn the_ui_tools_relay_to_a_tab_and_gate_money_like_an_order() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    set_pin(&state).await;
    let session = login(&state).await;
    let trading = unlock(&state, &session).await;
    let (token, token_id) = mint(
        &state,
        &session,
        &trading,
        "Claude",
        json!(["read", "ui", "trade"]),
    )
    .await;

    // Only the tab that received a request may answer it.
    {
        let (first, mut first_rx, active) = state.ui().register(None);
        let (second, _second_rx, _) = state.ui().register(None);
        active.store(i64::MAX, Ordering::Relaxed);
        let call = tokio::spawn({
            let state = state.clone();
            async move { state.ui().request(None, "state", json!({})).await }
        });
        let frame: Value =
            serde_json::from_str(&first_rx.recv().await.expect("frame")).expect("json");
        let id = frame["id"].as_u64().expect("id");
        assert!(!state.ui().resolve(second, id, json!({ "ok": true })).await);
        assert!(
            state
                .ui()
                .resolve(first, id, json!({ "ok": true, "result": { "ok": true } }))
                .await
        );
        assert!(call.await.expect("task").is_ok());
    }

    // A `ui` token without `trade` may look and command, never move money.
    let (ui_only, _) = mint(&state, &session, &trading, "View", json!(["ui"])).await;
    let no_trade = tool(
        &state,
        &ui_only,
        "ui_command",
        json!({ "command": "trade.market", "accountId": "any" }),
    )
    .await;
    assert_eq!(no_trade["isError"], json!(true), "{no_trade}");
    assert_eq!(code_of(&no_trade), "scope");

    // A token without `ui` neither lists nor calls the three tools.
    let (plain, _) = mint(&state, &session, &trading, "Reader", json!(["read"])).await;
    assert!(!tool_names(&state, &plain)
        .await
        .iter()
        .any(|name| name.starts_with("ui_")));
    let refused = rpc(&state, &plain, tools_call("ui_state", json!({}))).await;
    assert_eq!(refused["error"]["code"], json!(-32001), "{refused}");
    assert_eq!(refused["error"]["data"]["scope"], json!("ui"));

    // With `ui` they are listed, and without a tab nothing is queued.
    let names = tool_names(&state, &token).await;
    for name in ["ui_state", "ui_command", "ui_screenshot"] {
        assert!(
            names.contains(&name.to_owned()),
            "{name} missing: {names:?}"
        );
    }
    let empty = tool(&state, &token, "ui_state", json!({})).await;
    assert_eq!(empty["isError"], json!(true), "{empty}");
    assert_eq!(code_of(&empty), "no_ui_session");

    // A tab answers `ui_state` with what it shows.
    let saw = fake_tab(&state, |message| {
        assert_eq!(message["op"], json!("state"));
        json!({ "symbol": "EURUSD", "timeframe": "1h", "indicators": [] })
    })
    .await;
    let reply = tool(&state, &token, "ui_state", json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    assert_eq!(data(&reply)["symbol"], json!("EURUSD"));
    assert_eq!(saw.load(Ordering::Relaxed), 1);

    // A command is relayed with its params and the reply comes back.
    let saw = fake_tab(&state, |message| {
        assert_eq!(message["op"], json!("command"));
        assert_eq!(message["command"], json!("chart.symbol"));
        assert_eq!(message["params"], json!({ "symbol": "GBPUSD" }));
        json!({ "applied": true })
    })
    .await;
    let reply = tool(
        &state,
        &token,
        "ui_command",
        json!({ "command": "chart.symbol", "params": { "symbol": "GBPUSD" } }),
    )
    .await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    assert_eq!(data(&reply)["applied"], json!(true));
    assert_eq!(saw.load(Ordering::Relaxed), 1);

    // An unknown command is refused by the registry, not sent to the tab.
    let unknown = tool(&state, &token, "ui_command", json!({ "command": "nope" })).await;
    assert_eq!(unknown["isError"], json!(true), "{unknown}");
    assert_eq!(code_of(&unknown), "unknown_command");
    assert_eq!(saw.load(Ordering::Relaxed), 1);

    // A screenshot comes back as an MCP image block.
    let _ = fake_tab(&state, |message| {
        assert_eq!(message["op"], json!("screenshot"));
        json!({ "png": "aGk=", "mimeType": "image/png", "width": 1280, "height": 720 })
    })
    .await;
    let shot = tool(&state, &token, "ui_screenshot", json!({})).await;
    assert_eq!(shot["isError"], json!(false), "{shot}");
    assert_eq!(shot["content"][0]["type"], json!("image"));
    assert_eq!(shot["content"][0]["data"], json!("aGk="));

    // Money: the token may trade on a paper account, one order per hour.
    let paper = account(&state, &session, "Paper", "paper").await;
    mode_row(&state, &token_id, &paper, "auto", Some(1)).await;

    // The tab gate is off by default: refused, and nothing is relayed.
    let saw = fake_tab(&state, |_| json!({ "applied": true })).await;
    let off = tool(
        &state,
        &token,
        "ui_command",
        json!({ "command": "trade.market", "accountId": paper }),
    )
    .await;
    assert_eq!(off["isError"], json!(true), "{off}");
    assert_eq!(code_of(&off), "ui_money_disabled");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(saw.load(Ordering::Relaxed), 0);

    // The owner turns it on (a simulated account needs the unlocked session).
    let toggled = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({ "accountId": paper, "enabled": true })),
            Some(&session),
            Some(&trading),
            None,
        ),
    )
    .await;
    assert_eq!(toggled.status(), StatusCode::OK);

    // A bearer token cannot flip the setting: it is the owner's switch.
    let by_token = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({ "accountId": paper, "enabled": false })),
            None,
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(by_token.status(), StatusCode::FORBIDDEN);

    // On: relayed once, and the hour's single slot is spent.
    let applied = tool(
        &state,
        &token,
        "ui_command",
        json!({ "command": "trade.market", "accountId": paper }),
    )
    .await;
    assert_eq!(applied["isError"], json!(false), "{applied}");
    let capped = tool(
        &state,
        &token,
        "ui_command",
        json!({ "command": "trade.market", "accountId": paper }),
    )
    .await;
    let ui_refusal = data(&capped)["error"].clone();
    assert_eq!(ui_refusal["code"], json!("hourly_orders"), "{capped}");

    // The same account and caps through `order_execute` give the identical
    // refusal: one gate, no second weaker path.
    let order = tool(
        &state,
        &token,
        "order_execute",
        json!({
            "idempotencyKey": "ui-gate-1",
            "accountId": paper,
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.1
        }),
    )
    .await;
    assert_eq!(order["isError"], json!(true), "{order}");
    assert_eq!(data(&order)["error"], ui_refusal);

    // A live account needs the owner's PIN and the typed account name.
    let live = account(&state, &session, "Live", "fake").await;
    mode_row(&state, &token_id, &live, "auto", None).await;

    let without_pin = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({ "accountId": live, "enabled": true })),
            Some(&session),
            Some(&trading),
            None,
        ),
    )
    .await;
    assert_eq!(without_pin.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body(without_pin).await["error"]["code"],
        json!("pin_required")
    );

    let wrong_name = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({
                "accountId": live,
                "enabled": true,
                "pin": "123456",
                "accountName": "Something else"
            })),
            Some(&session),
            Some(&trading),
            None,
        ),
    )
    .await;
    assert_eq!(wrong_name.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body(wrong_name).await["error"]["code"],
        json!("account_name")
    );

    let wrong_pin = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({
                "accountId": live,
                "enabled": true,
                "pin": "999999",
                "accountName": "Live"
            })),
            Some(&session),
            Some(&trading),
            None,
        ),
    )
    .await;
    assert_eq!(wrong_pin.status(), StatusCode::UNAUTHORIZED);

    let enabled = call(
        &state,
        request(
            Method::POST,
            &ui_money_route(&token_id),
            Some(json!({
                "accountId": live,
                "enabled": true,
                "pin": "123456",
                "accountName": "Live"
            })),
            Some(&session),
            Some(&trading),
            None,
        ),
    )
    .await;
    assert_eq!(enabled.status(), StatusCode::OK);
    let row: i64 = sqlx::query_scalar(
        "SELECT ui_money FROM agent_modes WHERE token_id = ? AND account_id = ?",
    )
    .bind(&token_id)
    .bind(&live)
    .fetch_one(&state.pool)
    .await
    .expect("ui_money");
    assert_eq!(row, 1);

    // MCP cannot reach the switch: there is no tool for it.
    assert!(!tool_names(&state, &token)
        .await
        .iter()
        .any(|name| name.contains("money")));
}

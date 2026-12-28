//! 51.6 — agent trading: modes, caps and drafts, over the real MCP transport.

mod support;
use support::{body, call, cookie, request};

use axum::http::{header, Method, StatusCode};
use oc_core::broker::{BrokerAdapter, OrderStatus};
use ocd::AppState;
use serde_json::{json, Value};

async fn state() -> AppState {
    support::trading_state(&["EURUSD", "GBPUSD", "EURGBP"]).await
}

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
}

async fn pin_and_unlock(state: &AppState, session: &str) -> String {
    let set = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "123456"})),
            Some(session),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK);
    let unlocked = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "123456"})),
            Some(session),
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK);
    cookie(&unlocked, "ocd_trading").expect("unlock cookie")
}

async fn paper(state: &AppState, session: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Agent paper",
                "platform": "paper",
                "mode": "demo",
                "startingBalance": 10_000.0,
                "currency": "USD",
                "accounting": "hedging"
            })),
            Some(session),
        ),
    )
    .await;
    let created = body(response).await;
    created["id"].as_str().expect("account id").to_owned()
}

/// A `trade` token plus the accounts/modes it gets. Modes are a row; 51.8 is
/// the owner-facing UI for them, so the test writes the row the way it would.
async fn agent(
    state: &AppState,
    session: &str,
    unlock: &str,
    account: &str,
    mode: &str,
    caps: Value,
) -> String {
    let mut create = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": "agent",
            "scopes": ["trade", "read", "journal"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"]
        })),
        Some(session),
    );
    create.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let created = body(call(state, create).await).await;
    let token = created["token"].as_str().expect("token").to_owned();
    let id = created["tokenInfo"]["id"].as_str().expect("id").to_owned();
    let mut caps = caps.as_object().cloned().unwrap_or_default();
    caps.insert("mode".to_owned(), json!(mode));
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, max_lots_per_order, max_open_lots, \
         symbols, max_loss_per_day, max_orders_per_hour, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, 0)",
    )
    .bind(&id)
    .bind(account)
    .bind(caps.get("mode").and_then(Value::as_str).unwrap_or("none"))
    .bind(caps.get("maxLotsPerOrder").and_then(Value::as_f64))
    .bind(caps.get("maxOpenLots").and_then(Value::as_f64))
    .bind(json!(caps.get("symbols").cloned().unwrap_or(json!([]))).to_string())
    .bind(caps.get("maxLossPerDay").and_then(Value::as_f64))
    .bind(caps.get("maxOrdersPerHour").and_then(Value::as_i64))
    .execute(&state.pool)
    .await
    .expect("mode row");
    token
}

fn quote(state: &AppState, symbol: &str, bid: f64, ask: f64) {
    state.announce(ocd::ServerEvent::Tick {
        instrument: symbol.to_owned(),
        bid,
        ask,
        ts: 1_000,
    });
}

async fn tool(state: &AppState, token: &str, name: &str, args: Value) -> Value {
    let mut request = request(
        Method::POST,
        "/mcp",
        Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        })),
        None,
    );
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    let response = call(state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await
}

fn failed(value: &Value) -> bool {
    value["result"]["isError"] == json!(true)
}

fn reason(value: &Value) -> String {
    value["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn positions(state: &AppState, session: &str, account: &str) -> Vec<Value> {
    let mut request = request(
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        Some(session),
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let value = body(call(state, request).await).await;
    value["positions"].as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn an_expired_draft_never_executes_and_a_scope_is_not_a_mode() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;

    let draft = tool(&state, &auto, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();
    assert!(
        parsed["expiresAt"].as_i64().expect("expiresAt")
            - parsed["createdAt"].as_i64().expect("createdAt")
            == 900,
        "{parsed}"
    );
    // Fifteen minutes later, unconfirmed: the row is expired and nothing fills.
    sqlx::query("UPDATE order_drafts SET expires_at = 0 WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .expect("expire");
    let refused = tool(
        &state,
        &auto,
        "order_confirm",
        json!({ "id": id, "idempotencyKey": "expired-confirm" }),
    )
    .await;
    assert!(failed(&refused), "{refused}");
    assert!(reason(&refused).contains("draft_expired"), "{refused}");
    assert!(positions(&state, &session, &account).await.is_empty());
    let state_row: String = sqlx::query_scalar("SELECT state FROM order_drafts WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("draft row");
    assert_eq!(state_row, "expired");

    // A `trade` scope and a mode are two separate permissions: a `read` token
    // with an `auto` row still cannot call the tool.
    let read_only = {
        let mut create = request(
            Method::POST,
            "/api/api-tokens",
            Some(json!({ "label": "reader", "scopes": ["read"] })),
            Some(&session),
        );
        create.headers_mut().append(
            header::COOKIE,
            format!("ocd_trading={unlock}").parse().expect("cookie"),
        );
        let created = body(call(&state, create).await).await;
        let id = created["tokenInfo"]["id"]
            .as_str()
            .expect("token id")
            .to_owned();
        sqlx::query(
            "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
             VALUES (?, ?, 'auto', '[]', 0, 0)",
        )
        .bind(&id)
        .bind(&account)
        .execute(&state.pool)
        .await
        .expect("mode row");
        created["token"].as_str().expect("token").to_owned()
    };
    let refused = tool(&state, &read_only, "order_propose", order(&account, 0.1)).await;
    // A scope refusal is a JSON-RPC error, before the tool runs.
    assert_eq!(refused["error"]["code"], json!(-32001), "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("trade"),
        "{refused}"
    );

    // A successful execution is audited with the agent's id.
    let placed = tool(&state, &auto, "order_execute", order(&account, 0.1)).await;
    assert!(!failed(&placed), "{placed}");
    let id: String = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE label = 'agent' ORDER BY rowid ASC LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .expect("agent id");
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE actor = ? AND action = 'trade.place' AND result = 'ok'",
    )
    .bind(format!("agent:{id}"))
    .fetch_one(&state.pool)
    .await
    .expect("audit rows");
    assert!(rows >= 1, "the placement is audited against the agent");
}

#[tokio::test]
async fn draft_risk_is_converted_into_the_account_currency() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURGBP", 0.8600, 0.8602);
    let propose = agent(&state, &session, &unlock, &account, "propose", json!({})).await;
    let mut cross = order(&account, 0.1);
    cross["symbol"] = json!("EURGBP");
    cross["stop"] = json!(0.8500);
    let draft = tool(&state, &propose, "order_propose", cross).await;
    assert!(!failed(&draft), "{draft}");

    // Without a GBPUSD converter the risk is absent, never the GBP amount.
    let listed = drags(&state, &session).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(listed[0]["riskMoney"].is_null(), "{listed:?}");
    assert!(listed[0]["riskPercent"].is_null(), "{listed:?}");

    quote(&state, "GBPUSD", 1.25, 1.2502);
    let listed = drags(&state, &session).await;
    // 0.1 lot over 101 ticks (0.8601 to 0.8500) x $10 = GBP 101; at the 1.2501
    // midpoint that is USD 126.2601, or 1.262601% of the $10,000 equity.
    let money = listed[0]["riskMoney"].as_f64().expect("risk money");
    assert!((money - 126.2601).abs() < 1e-4, "{listed:?}");
    let percent = listed[0]["riskPercent"].as_f64().expect("risk percent");
    assert!((percent - 1.262601).abs() < 1e-5, "{listed:?}");
}

#[tokio::test]
async fn listing_a_draft_does_not_fill_a_resting_order() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "GBPUSD", 1.25, 1.2502);

    // A resting buy limit on the converter, below the market.
    let mut place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "resting-gbp",
            "symbol": "GBPUSD",
            "side": "buy",
            "kind": "limit",
            "lots": 0.1,
            "price": 1.20
        })),
        Some(&session),
    );
    place
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("account header"));
    let response = call(&state, place).await;
    let status = response.status();
    let placed = body(response).await;
    assert_eq!(status, StatusCode::OK, "{placed}");

    let propose = agent(&state, &session, &unlock, &account, "propose", json!({})).await;
    quote(&state, "EURGBP", 0.8600, 0.8602);
    let mut cross = order(&account, 0.1);
    cross["symbol"] = json!("EURGBP");
    cross["stop"] = json!(0.8500);
    let draft = tool(&state, &propose, "order_propose", cross).await;
    assert!(!failed(&draft), "{draft}");

    // The converter tick now trades through the resting limit. Reading the
    // draft list is a read: it must not fill or book anything.
    quote(&state, "GBPUSD", 1.10, 1.1002);
    let listed = drags(&state, &session).await;
    assert_eq!(listed.len(), 1, "{listed:?}");

    let store = ocd::broker::BrokerStore::new(state.pool.clone());
    let cell = state
        .paper()
        .broker(&store, &account)
        .await
        .expect("paper broker");
    let broker = cell.lock().await;
    let orders = broker.orders(&account);
    assert_eq!(orders.len(), 1, "{orders:?}");
    assert_eq!(
        orders[0].status,
        OrderStatus::Working,
        "GET /api/trading/drafts filled the resting order"
    );
}

#[tokio::test]
async fn the_owner_confirms_or_rejects_what_the_agent_proposed() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let propose = agent(&state, &session, &unlock, &account, "propose", json!({})).await;

    let draft = tool(&state, &propose, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();

    // The list is the owner's, with the numbers the sheet shows.
    let listed = drags(&state, &session).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["id"].as_str(), Some(id.as_str()));
    assert_eq!(listed[0]["note"], "");
    assert!(
        listed[0]["riskMoney"].as_f64().expect("risk") > 0.0,
        "{listed:?}"
    );
    assert!(
        listed[0]["riskPercent"].as_f64().expect("percent") > 0.0,
        "{listed:?}"
    );

    // Reject: no order, and the draft never comes back.
    let (status, rejected) = resolve(&state, &session, &id, "reject", &account, None).await;
    assert_eq!(status, StatusCode::OK, "{rejected}");
    assert_eq!(rejected["state"], "rejected");
    assert!(positions(&state, &session, &account).await.is_empty());
    assert!(drags(&state, &session).await.is_empty());

    // Confirm: one order, the draft is spent, and a second confirm is refused.
    let draft = tool(&state, &propose, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();
    let (status, confirmed) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["executed"], true, "{confirmed}");
    assert_eq!(positions(&state, &session, &account).await.len(), 1);
    let (status, again) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{again}");
    assert_eq!(again["error"]["code"], "draft_not_open", "{again}");
    assert_eq!(positions(&state, &session, &account).await.len(), 1);

    // An expired draft is refused and says why.
    let draft = tool(&state, &propose, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();
    sqlx::query("UPDATE order_drafts SET expires_at = 0 WHERE id = ?")
        .bind(&id)
        .execute(&state.pool)
        .await
        .expect("expire");
    let (status, expired) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{expired}");
    assert_eq!(expired["error"]["code"], "draft_expired", "{expired}");
    assert_eq!(positions(&state, &session, &account).await.len(), 1);
}

#[tokio::test]
async fn a_live_draft_needs_the_pin_to_confirm() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = ?")
        .bind(ocd::sources::owner())
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, trading_enabled, created_at, user_id) \
         VALUES ('live-2', 'Live', 'ctrader', 'live', 1, 0, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("live account");
    let agent = agent(
        &state,
        &session,
        &unlock,
        "live-2",
        "confirm",
        json!({"maxOpenLots": 1.0}),
    )
    .await;

    let draft = tool(&state, &agent, "order_propose", order("live-2", 0.1)).await;
    assert!(!failed(&draft), "{draft}");
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();

    let (status, locked) = resolve(&state, &session, &id, "confirm", "live-2", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{locked}");
    assert_eq!(locked["error"]["code"], "locked", "{locked}");
    // Nothing was spent: the draft is still open for a real confirmation.
    let row: String = sqlx::query_scalar("SELECT state FROM order_drafts WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("state");
    assert_eq!(row, "open");

    // Unlocked, the live path still cannot measure its open lots, so a
    // `max_open_lots` cap is a refusal rather than an assumed 0.
    let (status, capped) = resolve(&state, &session, &id, "confirm", "live-2", Some(&unlock)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{capped}");
    assert_eq!(capped["error"]["code"], "max_open_lots", "{capped}");
}

#[tokio::test]
async fn an_agent_token_cannot_read_or_approve_its_own_draft() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let token = agent(&state, &session, &unlock, &account, "confirm", json!({})).await;
    let draft = tool(&state, &token, "order_propose", order(&account, 0.1)).await;
    assert!(!failed(&draft), "{draft}");
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();

    // A bearer token is not the owner, whatever its scope: the human gate
    // cannot be the agent itself.
    for (method, uri, with_account) in [
        (Method::GET, "/api/trading/drafts".to_owned(), true),
        (
            Method::POST,
            format!("/api/trading/drafts/{id}/confirm"),
            true,
        ),
        (
            Method::POST,
            format!("/api/trading/drafts/{id}/reject"),
            true,
        ),
    ] {
        let mut request = request(method, &uri, None, None);
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().expect("header"),
        );
        if with_account {
            request
                .headers_mut()
                .insert("x-ocd-account", account.parse().expect("header"));
        }
        let response = call(&state, request).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{uri}: {:?}",
            body(response).await
        );
    }

    // Still open, and still zero orders.
    let row: String = sqlx::query_scalar("SELECT state FROM order_drafts WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("draft row");
    assert_eq!(row, "open");
    assert!(positions(&state, &session, &account).await.is_empty());
}

#[tokio::test]
async fn the_owner_confirm_still_obeys_caps_and_a_paused_agent() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let token = agent(&state, &session, &unlock, &account, "confirm", json!({})).await;

    let draft = tool(&state, &token, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();

    // The cap tightened after the draft was written still applies to the
    // owner's confirmation.
    sqlx::query("UPDATE agent_modes SET max_lots_per_order = 0.05 WHERE account_id = ?")
        .bind(&account)
        .execute(&state.pool)
        .await
        .expect("tighten");
    let (status, refused) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"]["code"], "max_lots", "{refused}");
    assert!(positions(&state, &session, &account).await.is_empty());

    // `none` is the owner's pause: it stops drafts written before the pause.
    sqlx::query(
        "UPDATE agent_modes SET mode = 'none', max_lots_per_order = NULL WHERE account_id = ?",
    )
    .bind(&account)
    .execute(&state.pool)
    .await
    .expect("pause");
    let (status, paused) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{paused}");
    assert_eq!(paused["error"]["code"], "agent_mode", "{paused}");
    assert!(positions(&state, &session, &account).await.is_empty());
}

#[tokio::test]
async fn revoking_an_agent_removes_its_modes_and_drafts() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    tool(&state, &auto, "order_propose", order(&account, 0.1)).await;
    let placed = tool(&state, &auto, "order_execute", order(&account, 0.1)).await;
    assert!(!failed(&placed), "{placed}");

    let id: String = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE label = 'agent' ORDER BY rowid DESC LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .expect("agent id");
    let mut revoke = request(
        Method::DELETE,
        &format!("/api/api-tokens/{id}"),
        None,
        Some(&session),
    );
    revoke.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    assert_eq!(call(&state, revoke).await.status(), StatusCode::OK);

    let modes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_modes WHERE token_id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("modes");
    let drafts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM order_drafts WHERE token_id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("drafts");
    let acceptances: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_acceptances WHERE token_id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("acceptances");
    assert_eq!(
        (modes, drafts, acceptances),
        (0, 0, 0),
        "a revoked agent leaves nothing"
    );
}

async fn drags(state: &AppState, session: &str) -> Vec<Value> {
    let value = body(
        call(
            state,
            request(Method::GET, "/api/trading/drafts", None, Some(session)),
        )
        .await,
    )
    .await;
    value["drafts"].as_array().cloned().unwrap_or_default()
}

async fn resolve(
    state: &AppState,
    session: &str,
    id: &str,
    action: &str,
    account: &str,
    unlock: Option<&str>,
) -> (StatusCode, Value) {
    resolve_with_body(state, session, id, action, account, unlock, None).await
}

async fn resolve_with_body(
    state: &AppState,
    session: &str,
    id: &str,
    action: &str,
    account: &str,
    unlock: Option<&str>,
    payload: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = request(
        Method::POST,
        &format!("/api/trading/drafts/{id}/{action}"),
        payload,
        Some(session),
    );
    req.headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    if let Some(unlock) = unlock {
        req.headers_mut().append(
            header::COOKIE,
            format!("ocd_trading={unlock}").parse().expect("cookie"),
        );
    }
    let response = call(state, req).await;
    (response.status(), body(response).await)
}

fn order(account: &str, lots: f64) -> Value {
    // `order_execute` needs a key of its own: the same key twice is the same
    // order, which is what stops a retried tool call from doubling it.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    json!({
        "accountId": account,
        "symbol": "EURUSD",
        "side": "buy",
        "kind": "market",
        "lots": lots,
        "stop": 1.0900,
        "idempotencyKey": format!("test-{n}")
    })
}

#[tokio::test]
async fn the_mode_decides_what_reaches_the_broker() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    // `none` (the default, no row at all) proposes nothing.
    let none = agent(&state, &session, &unlock, &account, "none", json!({})).await;
    let refused = tool(&state, &none, "order_propose", order(&account, 0.1)).await;
    assert!(failed(&refused), "{refused}");
    assert!(reason(&refused).contains("agent_mode"), "{refused}");

    // `propose` writes a draft and places nothing; confirm/execute are refused.
    let propose = agent(&state, &session, &unlock, &account, "propose", json!({})).await;
    let listed = {
        let mut request = request(
            Method::POST,
            "/mcp",
            Some(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list"
            })),
            None,
        );
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {propose}").parse().expect("header"),
        );
        body(call(&state, request).await).await
    };
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"order_propose"), "{listed}");
    assert!(!names.contains(&"order_confirm"), "{listed}");

    let draft = tool(&state, &propose, "order_propose", order(&account, 0.1)).await;
    assert!(!failed(&draft), "{draft}");
    let draft = &draft["result"]["content"][0]["text"];
    let text = draft.as_str().expect("text");
    let parsed: Value = serde_json::from_str(text).expect("draft json");
    assert_eq!(parsed["state"], "open", "{parsed}");
    assert!(
        parsed["origin"]
            .as_str()
            .expect("origin")
            .starts_with("agent:"),
        "{parsed}"
    );
    assert!(positions(&state, &session, &account).await.is_empty());
    let confirm = tool(
        &state,
        &propose,
        "order_confirm",
        json!({ "id": parsed["id"], "idempotencyKey": "propose-confirm" }),
    )
    .await;
    assert!(failed(&confirm), "{confirm}");
    let execute = tool(&state, &propose, "order_execute", order(&account, 0.1)).await;
    assert!(failed(&execute), "{execute}");
    assert!(reason(&execute).contains("agent_mode"), "{execute}");

    // `cancel` keeps it from ever executing.
    let cancelled = tool(
        &state,
        &propose,
        "order_cancel_draft",
        json!({ "id": parsed["id"] }),
    )
    .await;
    assert!(!failed(&cancelled), "{cancelled}");

    // A `confirm` draft cannot be self-approved: only the owner places it
    // (51.7 is the owner-facing surface).
    let confirm_token = agent(&state, &session, &unlock, &account, "confirm", json!({})).await;
    let draft = tool(
        &state,
        &confirm_token,
        "order_propose",
        order(&account, 0.1),
    )
    .await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let self_confirm = tool(
        &state,
        &confirm_token,
        "order_confirm",
        json!({ "id": parsed["id"], "idempotencyKey": "self-confirm" }),
    )
    .await;
    assert!(failed(&self_confirm), "{self_confirm}");
    assert_eq!(positions(&state, &session, &account).await.len(), 0);

    // `auto` executes at once, and confirms a draft once.
    let auto_token = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let direct = tool(&state, &auto_token, "order_execute", order(&account, 0.1)).await;
    assert!(!failed(&direct), "{direct}");
    let draft = tool(&state, &auto_token, "order_propose", order(&account, 0.1)).await;
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let confirm_args = json!({ "id": parsed["id"], "idempotencyKey": "auto-confirm" });
    let placed = tool(&state, &auto_token, "order_confirm", confirm_args.clone()).await;
    assert!(!failed(&placed), "{placed}");
    let placed: Value = serde_json::from_str(&reason(&placed)).expect("accepted json");
    assert_eq!(placed["accepted"], json!(true), "{placed}");
    assert_eq!(positions(&state, &session, &account).await.len(), 2);
    let again = tool(&state, &auto_token, "order_confirm", confirm_args).await;
    let again: Value = serde_json::from_str(&reason(&again)).expect("repeat json");
    assert_eq!(again, placed, "same key returns the same accepted answer");
    assert_eq!(
        positions(&state, &session, &account).await.len(),
        2,
        "no second order"
    );
}

#[tokio::test]
async fn every_cap_refuses_with_its_own_reason() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    let capped = agent(
        &state,
        &session,
        &unlock,
        &account,
        "auto",
        json!({
            "maxLotsPerOrder": 0.2,
            "symbols": ["EURUSD"],
            "maxOpenLots": 0.2,
            "maxOrdersPerHour": 2,
            "maxLossPerDay": 50.0
        }),
    )
    .await;

    let too_large = tool(&state, &capped, "order_propose", order(&account, 0.5)).await;
    assert!(reason(&too_large).contains("max_lots"), "{too_large}");

    let mut other_symbol = order(&account, 0.1);
    other_symbol["symbol"] = json!("GBPUSD");
    let wrong = tool(&state, &capped, "order_propose", other_symbol).await;
    assert!(reason(&wrong).contains("symbol_not_allowed"), "{wrong}");

    // Two open lots of 0.1 fill the 0.2 open cap.
    let first = tool(&state, &capped, "order_execute", order(&account, 0.1)).await;
    assert!(!failed(&first), "{first}");
    let second = tool(&state, &capped, "order_execute", order(&account, 0.1)).await;
    assert!(!failed(&second), "{second}");
    let over_open = tool(&state, &capped, "order_propose", order(&account, 0.1)).await;
    assert!(reason(&over_open).contains("max_open_lots"), "{over_open}");

    // The hourly counter counts drafts that were written, refusals or not.
    let per_hour = agent(
        &state,
        &session,
        &unlock,
        &account,
        "propose",
        json!({ "maxOrdersPerHour": 1 }),
    )
    .await;
    let one = tool(&state, &per_hour, "order_propose", order(&account, 0.05)).await;
    assert!(!failed(&one), "{one}");
    let two = tool(&state, &per_hour, "order_propose", order(&account, 0.05)).await;
    assert!(reason(&two).contains("hourly_orders"), "{two}");

    // A loss already booked today stops the agent even under its loss cap.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    sqlx::query(
        "INSERT INTO trades (id, account_id, symbol, side, opened_at, closed_at, status, \
         tick_size, lots_total, entry_avg, exit_avg, gross, net, source, created_at, updated_at) \
         VALUES ('loss-today', ?, 'EURUSD', 'buy', ?, ?, 'closed', '0.0001', 1.0, 11000, 11000, \
         -100, -100, 'manual', ?, ?)",
    )
    .bind(&account)
    .bind(now)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .expect("losing trade");
    let loss_capped = agent(
        &state,
        &session,
        &unlock,
        &account,
        "propose",
        json!({ "maxLossPerDay": 50.0 }),
    )
    .await;
    let daily = tool(&state, &loss_capped, "order_propose", order(&account, 0.1)).await;
    assert!(reason(&daily).contains("daily_loss"), "{daily}");

    // A live account never runs alone.
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, trading_enabled, created_at, user_id) \
         VALUES ('live-1', 'Live', 'ctrader', 'live', 1, 0, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("live account");
    let live = agent(&state, &session, &unlock, "live-1", "auto", json!({})).await;
    let mut live_order = order("live-1", 0.1);
    live_order["stop"] = json!(1.09);
    let refused = tool(&state, &live, "order_execute", live_order).await;
    assert!(reason(&refused).contains("auto_not_simulated"), "{refused}");
}

#[tokio::test]
async fn the_kill_switch_stops_an_auto_agent() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;

    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&session)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK, "kill switch");

    let refused = tool(&state, &auto, "order_execute", order(&account, 0.1)).await;
    assert!(failed(&refused), "{refused}");
    assert!(reason(&refused).contains("kill_switch"), "{refused}");
    assert!(positions(&state, &session, &account).await.is_empty());

    // The attempt is audited against the agent id.
    let id: String = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE label = 'agent' ORDER BY created_at DESC, rowid DESC \
         LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .expect("token id");
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE actor = ? AND action = 'mcp.call' AND result = 'error'",
    )
    .bind(format!("agent:{id}"))
    .fetch_one(&state.pool)
    .await
    .expect("audit rows");
    assert!(rows >= 1, "the refusal is audited");
}

/// 72.2 reviewer: only the human owner may confirm past an unknown order.
/// An agent token on `/api` and MCP `order_execute` cannot self-confirm, the
/// owner's unconfirmed draft stays open, and `confirmUnknown` places it.
#[tokio::test]
async fn an_agent_cannot_confirm_an_unknown_order_but_the_owner_can() {
    use oc_core::broker::{OrderIntent, OrderType, Side};

    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;

    // Seed an unknown order in the account's paper book.
    let store = ocd::broker::BrokerStore::new(state.pool.clone());
    let cell = state
        .paper()
        .broker(&store, &account)
        .await
        .expect("broker");
    let snapshot = {
        let mut broker = cell.lock().await;
        broker.set_time(1_000);
        broker.on_tick_at("EURUSD", 1.1000, 1.1002, 1_000);
        broker.simulate_unknown_next();
        let intent = OrderIntent {
            symbol: "EURUSD".to_owned(),
            side: Side::Buy,
            kind: OrderType::Market,
            lots: 0.1,
            price: None,
            stop: Some(1.09),
            take: Some(1.11),
        };
        let error = broker.place(&account, &intent, "pending-1");
        assert!(matches!(
            error,
            Err(oc_core::broker::BrokerError::UnknownOutcome(_))
        ));
        broker.clone()
    };
    store.save(&account, &snapshot).await.expect("save");

    // A bearer token over /api cannot supply the confirmation.
    let mut req = request(
        Method::POST,
        "/api/trading/orders",
        Some({
            let mut body = order(&account, 0.1);
            body["confirmUnknown"] = json!(true);
            body
        }),
        None,
    );
    req.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {auto}").parse().expect("header"),
    );
    req.headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let response = call(&state, req).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let refused = body(response).await;
    assert_eq!(
        refused["error"]["code"],
        json!("human_confirmation_required"),
        "{refused}"
    );

    // MCP order_execute cannot supply it either.
    let mut execute = order(&account, 0.1);
    execute["confirmUnknown"] = json!(true);
    let refused = tool(&state, &auto, "order_execute", execute).await;
    assert!(failed(&refused), "{refused}");
    assert!(
        reason(&refused).contains("human_confirmation_required"),
        "{refused}"
    );
    assert!(
        positions(&state, &session, &account).await.is_empty(),
        "an agent confirmation placed an order while one was unknown"
    );

    // The owner's draft waits while unconfirmed and stays open on refusal.
    let confirm_agent = agent(
        &state,
        &session,
        &unlock,
        &account,
        "confirm",
        json!({ "maxOpenLots": 1.0 }),
    )
    .await;
    let draft = tool(
        &state,
        &confirm_agent,
        "order_propose",
        order(&account, 0.1),
    )
    .await;
    assert!(!failed(&draft), "{draft}");
    let parsed: Value = serde_json::from_str(
        draft["result"]["content"][0]["text"]
            .as_str()
            .expect("text"),
    )
    .expect("draft json");
    let id = parsed["id"].as_str().expect("id").to_owned();

    let (status, refused) = resolve(&state, &session, &id, "confirm", &account, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["code"],
        json!("unknown_order_pending"),
        "{refused}"
    );
    let (draft_state, result): (String, Option<String>) =
        sqlx::query_as("SELECT state, result_json FROM order_drafts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("draft row");
    assert_eq!(draft_state, "open", "the refused draft was spent");
    assert_eq!(result, None, "the refused draft kept an error result");
    assert!(positions(&state, &session, &account).await.is_empty());

    let (status, confirmed) = resolve_with_body(
        &state,
        &session,
        &id,
        "confirm",
        &account,
        None,
        Some(json!({ "confirmUnknown": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["executed"], true, "{confirmed}");
    assert_eq!(positions(&state, &session, &account).await.len(), 1);
}

#[tokio::test]
async fn accepted_is_not_filled_and_idempotency_keys_are_scoped_and_expire() {
    let start = 1_000_000_i64;
    let state = state().await.with_clock(start);
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    state.announce(ocd::ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: start,
    });
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let other = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let mut events = state.subscribe();

    let body = json!({
        "accountId": account,
        "symbol": "EURUSD",
        "side": "buy",
        "kind": "market",
        "lots": 0.1,
        "stop": 1.0900,
        "idempotencyKey": "retry-key"
    });
    let first = tool(&state, &auto, "order_execute", body.clone()).await;
    assert!(!failed(&first), "{first}");
    let first: Value = serde_json::from_str(&reason(&first)).expect("accepted json");
    assert_eq!(first["accepted"], json!(true), "{first}");
    assert_eq!(first["status"], json!("accepted"), "{first}");
    let accepted_id = first["id"].as_str().expect("accepted id").to_owned();
    for forbidden in ["executed", "filled", "order", "price", "positionId"] {
        assert!(
            first.get(forbidden).is_none(),
            "accepted leaked {forbidden}: {first}"
        );
    }
    assert_eq!(positions(&state, &session, &account).await.len(), 1);

    // A retry with the same key returns the same answer and makes no order.
    let retry = tool(&state, &auto, "order_execute", body.clone()).await;
    let retry: Value = serde_json::from_str(&reason(&retry)).expect("retry json");
    assert_eq!(retry, first);
    assert_eq!(positions(&state, &session, &account).await.len(), 1);

    // The outcome arrives as a filled event on the stream, not in the answer.
    let mut filled = false;
    while let Ok(event) = events.try_recv() {
        if let ocd::ServerEvent::Trade { event, .. } = event {
            if event["type"] == json!("filled") && event["order_id"] == json!(accepted_id) {
                filled = true;
            }
        }
    }
    assert!(filled, "the accepted id must come back as a filled event");

    // Another token's same key is a different key: it places its own order.
    let other_reply = tool(&state, &other, "order_execute", body.clone()).await;
    assert!(!failed(&other_reply), "{other_reply}");
    let other_json: Value = serde_json::from_str(&reason(&other_reply)).expect("other json");
    assert_ne!(other_json["id"], json!(accepted_id));
    assert_eq!(positions(&state, &session, &account).await.len(), 2);

    // A draft confirmation is a money call too: accepted, idempotent by key.
    let draft = tool(&state, &auto, "order_propose", order(&account, 0.1)).await;
    let draft: Value = serde_json::from_str(&reason(&draft)).expect("draft json");
    let draft_id = draft["id"].as_str().expect("draft id");
    let confirm_args = json!({ "id": draft_id, "idempotencyKey": "confirm-key" });
    let confirmed = tool(&state, &auto, "order_confirm", confirm_args.clone()).await;
    assert!(!failed(&confirmed), "{confirmed}");
    let confirmed: Value = serde_json::from_str(&reason(&confirmed)).expect("confirm json");
    assert_eq!(confirmed["accepted"], json!(true), "{confirmed}");
    assert!(confirmed.get("executed").is_none(), "{confirmed}");
    assert!(confirmed.get("order").is_none(), "{confirmed}");
    let repeated = tool(&state, &auto, "order_confirm", confirm_args).await;
    let repeated: Value = serde_json::from_str(&reason(&repeated)).expect("repeat confirm");
    assert_eq!(repeated, confirmed);
    assert_eq!(positions(&state, &session, &account).await.len(), 3);

    // After a day the key is gone: the same key makes a new order.
    let later = start + 86_401;
    state.set_clock(later);
    state.announce(ocd::ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: later,
    });
    let expired_retry = tool(&state, &auto, "order_execute", body).await;
    assert!(!failed(&expired_retry), "{expired_retry}");
    let expired_retry: Value =
        serde_json::from_str(&reason(&expired_retry)).expect("expired retry json");
    assert_ne!(expired_retry["id"], json!(accepted_id));
    assert_eq!(positions(&state, &session, &account).await.len(), 4);
}

#[tokio::test]
async fn quota_refusal_names_reset_and_stop_all_stops_agents_scripts_and_keys() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let first = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let second = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");

    // Quota exhaustion carries the next reset time (UTC midnight).
    let quota_token = agent(&state, &session, &unlock, &account, "auto", json!({})).await;
    let quota_id: String = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE label = 'agent' ORDER BY created_at DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&state.pool)
    .await
    .expect("quota token id");
    sqlx::query(
        "UPDATE api_tokens SET daily_quota = 1, calls_day = NULL, calls_today = 0 WHERE id = ?",
    )
    .bind(&quota_id)
    .execute(&state.pool)
    .await
    .expect("set quota");
    let one = tool(&state, &quota_token, "capabilities", json!({})).await;
    assert!(!failed(&one), "{one}");
    let exhausted = tool(&state, &quota_token, "capabilities", json!({})).await;
    assert!(failed(&exhausted), "{exhausted}");
    let reason = reason(&exhausted);
    assert!(reason.contains("quota_exhausted"), "{reason}");
    assert!(reason.contains("resets at"), "{reason}");
    assert!(reason.contains("Z"), "{reason}");

    // Two agents run an order and leave acceptance keys behind; a server
    // script is armed for the same owner.
    let mut body = order(&account, 0.1);
    body["idempotencyKey"] = json!("stop-all-key");
    let placed = tool(&state, &first, "order_execute", body.clone()).await;
    assert!(!failed(&placed), "{placed}");
    let placed_two = tool(&state, &second, "order_execute", body).await;
    assert!(!failed(&placed_two), "{placed_two}");
    sqlx::query(
        "INSERT INTO scripts (id, user_id, name, kind, created_at, armed) \
         VALUES ('stop-script', ?, 'Armed', 'indicator', 1, 1)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("armed script");
    sqlx::query(
        "UPDATE agent_modes SET ui_money = 1 WHERE token_id IN (SELECT id FROM api_tokens)",
    )
    .execute(&state.pool)
    .await
    .expect("ui money on");
    let keys_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_acceptances")
        .fetch_one(&state.pool)
        .await
        .expect("keys");
    assert_eq!(keys_before, 2);

    let stopped = call(
        &state,
        support::session_request(Method::POST, "/api/trading/agents/stop-all", None, &session),
    )
    .await;
    assert_eq!(stopped.status(), StatusCode::OK);
    let modes: Vec<(String, i64)> =
        sqlx::query_as("SELECT mode, ui_money FROM agent_modes ORDER BY token_id")
            .fetch_all(&state.pool)
            .await
            .expect("modes");
    assert!(modes.len() >= 2);
    assert!(modes
        .iter()
        .all(|(mode, ui_money)| mode == "none" && *ui_money == 0));
    let armed: i64 = sqlx::query_scalar("SELECT armed FROM scripts WHERE id = 'stop-script'")
        .fetch_one(&state.pool)
        .await
        .expect("armed");
    assert_eq!(armed, 0);
    let keys_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM agent_acceptances")
        .fetch_one(&state.pool)
        .await
        .expect("keys");
    assert_eq!(keys_after, 0, "stop-all clears in-flight idempotency keys");
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'agents.stop_all' AND result = 'ok'",
    )
    .fetch_one(&state.pool)
    .await
    .expect("audit");
    assert_eq!(events, 1, "stop-all writes one journal event");
}

#[tokio::test]
async fn accepted_key_reuse_is_refused_and_confirm_recovers_after_ledger_loss() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let account = paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let auto = agent(&state, &session, &unlock, &account, "auto", json!({})).await;

    let mut body = order(&account, 0.1);
    body["idempotencyKey"] = json!("same-key");
    let first = tool(&state, &auto, "order_execute", body.clone()).await;
    assert!(!failed(&first), "{first}");
    let mut different = body;
    different["lots"] = json!(0.2);
    let reused = tool(&state, &auto, "order_execute", different).await;
    assert!(
        failed(&reused),
        "a different request under the same key must be refused: {reused}"
    );
    assert!(reason(&reused).contains("idempotency"), "{reused}");
    assert_eq!(positions(&state, &session, &account).await.len(), 1);

    // A draft that already executed still answers accepted if its ledger row
    // was lost between the placement and the reply.
    let draft = tool(&state, &auto, "order_propose", order(&account, 0.1)).await;
    let draft: Value = serde_json::from_str(&reason(&draft)).expect("draft json");
    let args = json!({
        "id": draft["id"].as_str().expect("draft id"),
        "idempotencyKey": "confirm-recover"
    });
    let first_confirm = tool(&state, &auto, "order_confirm", args.clone()).await;
    assert!(!failed(&first_confirm), "{first_confirm}");
    let first_confirm: Value = serde_json::from_str(&reason(&first_confirm)).expect("accepted");
    sqlx::query("DELETE FROM agent_acceptances WHERE idempotency_key = 'confirm-recover'")
        .execute(&state.pool)
        .await
        .expect("drop ledger row");
    let recovered = tool(&state, &auto, "order_confirm", args).await;
    assert!(!failed(&recovered), "{recovered}");
    let recovered: Value = serde_json::from_str(&reason(&recovered)).expect("recovered");
    assert_eq!(recovered, first_confirm);
    assert_eq!(positions(&state, &session, &account).await.len(), 2);
}

#[tokio::test]
async fn stop_all_agents_needs_a_password_session_not_an_open_network_client() {
    let state = state().await.with_open_nets("127.0.0.1/32");
    let response = call(
        &state,
        support::anonymous_request(Method::POST, "/api/trading/agents/stop-all"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let payload = body(response).await;
    assert_eq!(
        payload["error"]["code"],
        json!("session_required"),
        "{payload}"
    );
}

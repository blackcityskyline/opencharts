//! 44.2 — the trading routes on the paper broker.

mod support;
use std::net::SocketAddr;
use support::{body, call, cookie, request, SPEC};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{db::open_memory, paper, AppState, ServerEvent};
use serde_json::{json, Value};

async fn state() -> AppState {
    support::trading_state(&["EURUSD", "GBPUSD", "EURGBP"]).await
}

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
}

async fn create_account(
    state: &AppState,
    session: &str,
    platform: &str,
    mode: &str,
    extra: Value,
) -> (StatusCode, Value) {
    let mut payload = json!({"label": "Account", "platform": platform, "mode": mode});
    for (key, value) in extra.as_object().expect("object") {
        payload[key] = value.clone();
    }
    let response = call(
        state,
        request(Method::POST, "/api/accounts", Some(payload), Some(session)),
    )
    .await;
    let status = response.status();
    (status, body(response).await)
}

async fn create_paper(state: &AppState, session: &str) -> String {
    let (status, created) = create_account(
        state,
        session,
        "paper",
        "demo",
        json!({"startingBalance": 10_000.0, "currency": "USD", "accounting": "hedging"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    created["id"].as_str().expect("account id").to_owned()
}

fn quote(state: &AppState, symbol: &str, bid: f64, ask: f64) {
    quote_at(state, symbol, bid, ask, 1_000);
}

fn quote_at(state: &AppState, symbol: &str, bid: f64, ask: f64, ts: i64) {
    state.announce(ServerEvent::Tick {
        instrument: symbol.to_owned(),
        bid,
        ask,
        ts,
    });
}

fn order(token: Option<&str>, key: &str, account: &str, symbol: &str, lots: f64) -> Request<Body> {
    let mut request = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": key,
            "symbol": symbol,
            "side": "buy",
            "kind": "market",
            "lots": lots,
            "stop": 1.09
        })),
        token,
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn cross_order(
    token: Option<&str>,
    key: &str,
    account: &str,
    symbol: &str,
    lots: f64,
) -> Request<Body> {
    let mut request = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": key,
            "symbol": symbol,
            "side": "buy",
            "kind": "market",
            "lots": lots
        })),
        token,
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn bearer(request: &mut Request<Body>, token: &str) {
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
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

#[tokio::test]
async fn every_guard_refuses_with_its_own_code() {
    let state = state().await;
    let session = login(&state).await;
    let (_, off) = create_account(&state, &session, "fake", "demo", json!({})).await;
    let off = off["id"].as_str().expect("id").to_owned();
    let (_, live) = create_account(
        &state,
        &session,
        "fake",
        "live",
        json!({"tradingEnabled": true, "confirmLive": true}),
    )
    .await;
    let live = live["id"].as_str().expect("id").to_owned();
    let paper = create_paper(&state, &session).await;

    // No auth at all.
    let response = call(&state, order(None, "g1", &paper, "EURUSD", 0.1)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // An open-network client is authenticated but never trades.
    let open = state.clone().with_open_nets("127.0.0.0/8");
    let mut req = order(None, "g2", &paper, "EURUSD", 0.1);
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    let response = call(&open, req).await;
    let payload = body(response).await;
    assert_eq!(payload["error"]["code"], "open_network");

    // Trading off.
    let response = call(&state, order(Some(&session), "g3", &off, "EURUSD", 0.1)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await["error"]["code"], "account_disabled");

    // Non-paper accounts need the unlock; paper does not.
    let response = call(&state, order(Some(&session), "g4", &live, "EURUSD", 0.1)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await["error"]["code"], "locked");

    // Kill switch beats the unlock.
    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&session)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK);
    let response = call(&state, order(Some(&session), "g5", &paper, "EURUSD", 0.1)).await;
    assert_eq!(body(response).await["error"]["code"], "kill_switch");
}

#[tokio::test]
async fn paper_is_exempt_from_the_unlock_and_a_repeat_key_never_doubles() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    let first = call(&state, order(Some(&session), "same", &paper, "EURUSD", 0.5)).await;
    assert_eq!(first.status(), StatusCode::OK);
    let ack = body(first).await;
    let order_id = ack["order"]["order_id"].as_str().expect("order").to_owned();

    let second = call(&state, order(Some(&session), "same", &paper, "EURUSD", 0.5)).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(body(second).await["order"]["order_id"], order_id);

    let positions = call(&state, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/positions"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    let payload = body(positions).await;
    assert_eq!(payload["positions"].as_array().expect("positions").len(), 1);
    assert_eq!(payload["positions"][0]["lots"], 0.5);

    // The balance read is available too.
    let balance = call(&state, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/balance"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(body(balance).await["balance"]["balance"], 10_000.0);

    // Every action wrote an audit row.
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit WHERE account_id = ? ORDER BY id")
            .bind(&paper)
            .fetch_all(&state.pool)
            .await
            .expect("audit");
    assert_eq!(
        actions,
        vec!["account.create", "trade.place", "trade.place"]
    );
}

/// 70.3: the venue's lot grid is part of the order check. The paper route
/// never loaded an `ExecutionSpec` into the broker, so a size off the 0.01
/// grid (0.005) was accepted and filled although every venue on that grid
/// refuses it.
#[tokio::test]
async fn an_order_off_the_lot_grid_is_refused() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    let off_grid = call(
        &state,
        order(Some(&session), "grid-1", &paper, "EURUSD", 0.005),
    )
    .await;
    assert_eq!(off_grid.status(), StatusCode::BAD_REQUEST);
    let payload = body(off_grid).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("0.01"), "{message}");

    let on_grid = call(
        &state,
        order(Some(&session), "grid-2", &paper, "EURUSD", 0.01),
    )
    .await;
    assert_eq!(on_grid.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_restart_restores_positions_and_the_idempotency_table() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let placed = call(&state, order(Some(&session), "keep", &paper, "EURUSD", 0.5)).await;
    assert_eq!(placed.status(), StatusCode::OK);

    // A new process on the same database: the broker is reloaded from sqlite.
    let restarted = AppState::new(state.pool.clone(), "secret").with_symbol_spec("EURUSD", SPEC);
    let positions = call(&restarted, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/positions"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(
        body(positions).await["positions"]
            .as_array()
            .expect("array")
            .len(),
        1
    );
    let replay = call(
        &restarted,
        order(Some(&session), "keep", &paper, "EURUSD", 0.5),
    )
    .await;
    assert_eq!(replay.status(), StatusCode::OK);
    let again = call(&restarted, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/positions"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(
        body(again).await["positions"]
            .as_array()
            .expect("array")
            .len(),
        1
    );
}

#[tokio::test]
async fn a_stop_hit_closes_once_and_joins_the_journal() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let mut events = state.subscribe();

    let placed = call(&state, order(Some(&session), "stop", &paper, "EURUSD", 1.0)).await;
    assert_eq!(placed.status(), StatusCode::OK);

    paper::tick(&state, "EURUSD", 1.089, 1.0892, 2_000).await;

    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status FROM trades WHERE account_id = ?")
            .bind(&paper)
            .fetch_all(&state.pool)
            .await
            .expect("journal");
    assert_eq!(statuses, vec!["closed"]);

    let positions = call(&state, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/positions"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert!(body(positions).await["positions"]
        .as_array()
        .expect("array")
        .is_empty());

    // The place announced one fill; the stop announced one close, never more.
    let mut filled = 0;
    let mut closed = 0;
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::Trade { account, event, .. } = event {
            assert_eq!(account, paper);
            match event["type"].as_str().expect("type") {
                "filled" => filled += 1,
                "closed" => closed += 1,
                _ => {}
            }
        }
    }
    assert_eq!((filled, closed), (1, 1));
    let fills: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM trade_fills WHERE trade_id IN \
         (SELECT id FROM trades WHERE account_id = ?) AND kind = 'exit'",
    )
    .bind(&paper)
    .fetch_one(&state.pool)
    .await
    .expect("fills");
    assert_eq!(fills, 1);
}

#[tokio::test]
async fn a_trade_token_enforces_its_scope_limits_and_symbols() {
    let state = state().await;
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    let create = |scopes: Value, max_lots: Value, symbols: Value| {
        let mut req = request(
            Method::POST,
            "/api/api-tokens",
            Some(json!({
                "label": "bot",
                "scopes": scopes,
                "maxLots": max_lots,
                "symbols": symbols
            })),
            Some(&session),
        );
        req.headers_mut().append(
            header::COOKIE,
            format!("ocd_trading={unlock}").parse().expect("cookie"),
        );
        req
    };
    let read_only = call(&state, create(json!(["read"]), Value::Null, json!([]))).await;
    let read_token = body(read_only).await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    let mut req = order(None, "t0", &paper, "EURUSD", 0.1);
    bearer(&mut req, &read_token);
    assert_eq!(
        body(call(&state, req).await).await["error"]["code"],
        "scope"
    );

    let trade_token = call(
        &state,
        create(json!(["trade"]), json!(0.5), json!(["EURUSD"])),
    )
    .await;
    let created = body(trade_token).await;
    let trade_token = created["token"].as_str().expect("token").to_owned();
    let trade_id = created["tokenInfo"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();

    // 51.6: a trade token on `/api` needs `auto` mode on the account; with no
    // row (the default) the order is refused before the broker.
    let mut no_mode = order(None, "t0b", &paper, "EURUSD", 0.1);
    bearer(&mut no_mode, &trade_token);
    assert_eq!(
        body(call(&state, no_mode).await).await["error"]["code"],
        "agent_mode"
    );
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
         VALUES (?, ?, 'auto', '[]', 0, 0)",
    )
    .bind(&trade_id)
    .bind(&paper)
    .execute(&state.pool)
    .await
    .expect("mode row");

    let mut too_large = order(None, "t1", &paper, "EURUSD", 1.0);
    bearer(&mut too_large, &trade_token);
    assert_eq!(
        body(call(&state, too_large).await).await["error"]["code"],
        "max_lots"
    );

    let mut other_symbol = order(None, "t2", &paper, "GBPUSD", 0.1);
    bearer(&mut other_symbol, &trade_token);
    assert_eq!(
        body(call(&state, other_symbol).await).await["error"]["code"],
        "symbol_not_allowed"
    );

    let mut allowed = order(None, "t3", &paper, "EURUSD", 0.1);
    bearer(&mut allowed, &trade_token);
    assert_eq!(call(&state, allowed).await.status(), StatusCode::OK);
}

/// A real venue adapter, from the guard's point of view: not simulated.
struct RealFake;

impl oc_core::broker::BrokerAdapter for RealFake {
    fn test_connection(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn capabilities(&self) -> oc_core::broker::Capabilities {
        unimplemented!("not used by the guard")
    }
    fn accounts(&self) -> Vec<oc_core::broker::Account> {
        Vec::new()
    }
    fn balance(&self, _: &str) -> Option<oc_core::broker::Balance> {
        None
    }
    fn positions(&self, _: &str) -> Vec<oc_core::broker::Position> {
        Vec::new()
    }
    fn orders(&self, _: &str) -> Vec<oc_core::broker::Order> {
        Vec::new()
    }
    fn place(
        &mut self,
        _: &str,
        _: &oc_core::broker::OrderIntent,
        _: &str,
    ) -> Result<oc_core::broker::PlaceAck, oc_core::broker::BrokerError> {
        unimplemented!("not used by the guard")
    }
    fn modify(
        &mut self,
        _: &str,
        _: &str,
        _: &oc_core::broker::OrderPatch,
    ) -> Result<(), oc_core::broker::BrokerError> {
        unimplemented!("not used by the guard")
    }
    fn cancel(&mut self, _: &str, _: &str) -> Result<(), oc_core::broker::BrokerError> {
        unimplemented!("not used by the guard")
    }
    fn close(
        &mut self,
        _: &str,
        _: &oc_core::broker::PartClose,
    ) -> Result<(), oc_core::broker::BrokerError> {
        unimplemented!("not used by the guard")
    }
    fn events(&mut self) -> Vec<oc_core::broker::BrokerEvent> {
        Vec::new()
    }
    fn on_tick(&mut self, _: &str, _: f64, _: f64) {}
}

#[tokio::test]
async fn the_exemption_follows_the_adapter_not_the_label() {
    use std::sync::Arc;

    use ocd::{accounts::AdapterFactory, secrets::SecretStore};

    let pool = open_memory().await.expect("db");
    let factory: AdapterFactory = Arc::new(|_, _| Ok(Box::new(RealFake)));
    let state = AppState::new(pool.clone(), "secret")
        .with_trading_idle(60)
        .with_symbol_spec("EURUSD", SPEC)
        .with_secrets(Some(Arc::new(SecretStore::for_tests([7_u8; 32], pool))))
        .with_adapters(Some(factory));
    let session = login(&state).await;

    // The owner labelled it `paper`, but the broker behind it is real.
    let (status, created) = create_account(
        &state,
        &session,
        "fake",
        "demo",
        json!({"label": "paper", "tradingEnabled": true, "credential": "pw"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(&state, order(Some(&session), "r1", &id, "EURUSD", 0.1)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await["error"]["code"], "locked");

    // A real paper account still trades without the PIN.
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let response = call(&state, order(Some(&session), "p1", &paper, "EURUSD", 0.1)).await;
    assert_eq!(response.status(), StatusCode::OK);
}

/// 70.16: a cross pair on a USD account is valued through the live converting
/// pair, and a missing converter is a named refusal, never a 1.0 rate.
#[tokio::test]
async fn a_cross_pair_is_refused_without_its_converter_and_valued_with_it() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURGBP", 0.8600, 0.8602);

    let refused = call(
        &state,
        order(Some(&session), "cross-1", &paper, "EURGBP", 0.1),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let payload = body(refused).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("GBPUSD"), "{message}");

    quote(&state, "GBPUSD", 1.25, 1.2502);
    let placed = call(
        &state,
        order(Some(&session), "cross-2", &paper, "EURGBP", 0.1),
    )
    .await;
    let status = placed.status();
    let payload = body(placed).await;
    assert_eq!(status, StatusCode::OK, "{payload}");

    let balance = call(&state, {
        let mut req = request(
            Method::GET,
            &format!("/api/trading/accounts/{paper}/balance"),
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    let equity = body(balance).await["balance"]["equity"]
        .as_f64()
        .expect("equity");
    // 2 ticks x $10 x 0.1 lot = GBP 2; at 1.2501 that is USD 2.5002.
    assert!((equity - 9_997.499_8).abs() < 1e-6, "{equity}");
}

/// 70.16: leverage is an account setting. Unset means margin is not modelled;
/// set, the free-margin check refuses an order the balance cannot carry.
#[tokio::test]
async fn leverage_is_per_account_and_gates_the_margin_check() {
    let state = state().await;
    let session = login(&state).await;
    let unlevered = create_paper(&state, &session).await;
    let (status, created) = create_account(
        &state,
        &session,
        "paper",
        "demo",
        json!({"startingBalance": 10_000.0, "currency": "USD", "leverage": 10.0}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let levered = created["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.1000, 1.1002);

    // 10 lots at 1.1 with 10x is $110,000 of margin on a $10,000 balance.
    let refused = call(
        &state,
        order(Some(&session), "lev-1", &levered, "EURUSD", 10.0),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let payload = body(refused).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("margin"), "{message}");

    // The same size on an account with no leverage: margin is not modelled.
    let accepted = call(
        &state,
        order(Some(&session), "lev-2", &unlevered, "EURUSD", 10.0),
    )
    .await;
    assert_eq!(accepted.status(), StatusCode::OK);

    // 0.5 lot needs $5,500 and fits.
    let fits = call(
        &state,
        order(Some(&session), "lev-3", &levered, "EURUSD", 0.5),
    )
    .await;
    assert_eq!(fits.status(), StatusCode::OK);
}

/// 70.16: `modify` runs the same lot grid as `place`, so an off-grid size is
/// refused on the route, not only in the broker.
#[tokio::test]
async fn an_off_grid_modify_is_refused() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let placed = call(&state, {
        let mut req = request(
            Method::POST,
            "/api/trading/orders",
            Some(json!({
                "idempotencyKey": "modify-1",
                "symbol": "EURUSD",
                "side": "buy",
                "kind": "limit",
                "lots": 0.1,
                "price": 1.09,
            })),
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(placed.status(), StatusCode::OK);
    let order_id = body(placed).await["order"]["order_id"]
        .as_str()
        .expect("order")
        .to_owned();

    // Drop the grid the place route persisted, and the live cell with it: only
    // the modify route can supply the spec now, so a missing gate is visible.
    state.paper().forget(&paper).await;
    let stored: String = sqlx::query_scalar("SELECT state FROM paper_broker WHERE id = ?")
        .bind(&paper)
        .fetch_one(&state.pool)
        .await
        .expect("stored broker");
    let mut stored: Value = serde_json::from_str(&stored).expect("broker json");
    stored
        .as_object_mut()
        .expect("broker object")
        .remove("exec_specs");
    sqlx::query("UPDATE paper_broker SET state = ? WHERE id = ?")
        .bind(stored.to_string())
        .bind(&paper)
        .execute(&state.pool)
        .await
        .expect("store the broker without a spec");

    let patched = call(&state, {
        let mut req = request(
            Method::PATCH,
            &format!("/api/trading/orders/{order_id}"),
            Some(json!({"lots": 0.105})),
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(patched.status(), StatusCode::BAD_REQUEST);
    let payload = body(patched).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("multiple") || message.contains("0.01"),
        "{message}"
    );
}

fn account_get(token: &str, account: &str, path: &str) -> Request<Body> {
    let mut request = request(Method::GET, path, None, Some(token));
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn account_post(token: &str, account: &str, path: &str, body: Value) -> Request<Body> {
    let mut request = request(Method::POST, path, Some(body), Some(token));
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn account_patch(token: &str, account: &str, path: &str, body: Value) -> Request<Body> {
    let mut request = request(Method::PATCH, path, Some(body), Some(token));
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

async fn close_position(state: &AppState, token: &str, account: &str, id: &str) -> Response {
    call(
        state,
        account_post(
            token,
            account,
            &format!("/api/trading/positions/{id}/close"),
            json!({}),
        ),
    )
    .await
}

async fn position_id(state: &AppState, token: &str, account: &str) -> String {
    let positions = body(
        call(
            state,
            account_get(
                token,
                account,
                &format!("/api/trading/accounts/{account}/positions"),
            ),
        )
        .await,
    )
    .await;
    positions["positions"][0]["id"]
        .as_str()
        .expect("position id")
        .to_owned()
}

/// 70.23: the converter limit is a setting. A converter that ticks every 200 s
/// is refused at the 120 s default, naming the quote age and the limit, and
/// accepted once the owner raises the limit to 300 s.
#[tokio::test]
async fn the_converter_limit_is_a_setting_and_the_refusal_names_age_and_limit() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote_at(&state, "EURGBP", 0.8600, 0.8602, 1_000);
    quote_at(&state, "GBPUSD", 1.25, 1.2502, 1_000);
    let placed = call(
        &state,
        cross_order(Some(&session), "limit-feed", &paper, "EURGBP", 0.1),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK);
    let position = position_id(&state, &session, &paper).await;

    // A new EURGBP tick arrives 200 s later; the converter is still the 1000
    // tick, so it is 200 s old at 1200.
    quote_at(&state, "EURGBP", 0.8650, 0.8652, 1_200);
    ocd::paper::tick(&state, "EURGBP", 0.8650, 0.8652, 1_200).await;
    state.set_clock(1_200);
    let refused = close_position(&state, &session, &paper, &position).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let payload = body(refused).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("GBPUSD"),
        "the refusal names the converter: {message}"
    );
    assert!(
        message.contains("200"),
        "the refusal shows the quote age: {message}"
    );
    assert!(
        message.contains("120"),
        "the refusal shows the limit: {message}"
    );

    // The settings row owns the limit: 300 s accepts the same 200 s-old feed.
    let saved = call(
        &state,
        request(
            Method::PUT,
            "/api/kv/oc_watch",
            Some(json!({
                "value": json!({ "conversionTtlSeconds": 300 }).to_string()
            })),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(saved.status(), StatusCode::OK);
    let accepted = close_position(&state, &session, &paper, &position).await;
    let status = accepted.status();
    let payload = body(accepted).await;
    assert_eq!(status, StatusCode::OK, "{payload}");
}

/// 70.20: a stale converter refuses the close and names the book unpriced; a
/// fresh tick restores the rate and the close books it.
#[tokio::test]
async fn a_stale_converter_refuses_the_close_and_a_fresh_one_values_it() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote_at(&state, "EURGBP", 0.8600, 0.8602, 1_000);
    quote_at(&state, "GBPUSD", 1.25, 1.2502, 1_000);
    let placed = call(
        &state,
        cross_order(Some(&session), "stale-1", &paper, "EURGBP", 0.1),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK);
    let position = position_id(&state, &session, &paper).await;

    // Time moves to 2000 with a new EURGBP quote, but GBPUSD stays at 1000:
    // the converter is older than 120 s and the close must be refused.
    quote_at(&state, "EURGBP", 0.8650, 0.8652, 2_000);
    ocd::paper::tick(&state, "EURGBP", 0.8650, 0.8652, 2_000).await;
    state.set_clock(2_000);
    let refused = close_position(&state, &session, &paper, &position).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let payload = body(refused).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("GBPUSD"), "{message}");
    let balance = body(
        call(
            &state,
            account_get(
                &session,
                &paper,
                &format!("/api/trading/accounts/{paper}/balance"),
            ),
        )
        .await,
    )
    .await;
    let unpriced = balance["balance"]["unpriced"].as_array().expect("unpriced");
    assert_eq!(unpriced, &vec![Value::from("EURGBP")], "{balance}");

    // A fresh GBPUSD quote at 2000 restores the rate; the close uses it.
    quote_at(&state, "GBPUSD", 1.30, 1.3002, 2_000);
    ocd::paper::tick(&state, "EURGBP", 0.8650, 0.8652, 2_000).await;
    let closed = close_position(&state, &session, &paper, &position).await;
    assert_eq!(closed.status(), StatusCode::OK);
    let trades = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/journal/trades?accounts={paper}"),
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let trade = &trades["trades"][0];
    assert_eq!(trade["status"], "closed", "{trades}");
    // 48 ticks x 10 x 0.1 lot = GBP 48; at 1.3001 that is USD 62.4048.
    let net = trade["net"].as_f64().expect("net");
    assert!((net - 62.4048).abs() < 1e-6, "{net}");
}

/// Reviewer finding on 70.20: a dead converter feed must go stale when wall
/// time passes, even when no new tick arrives to move the broker's clock.
#[tokio::test]
async fn a_dead_converter_feed_goes_stale_without_a_tick() {
    let state = state().await.with_clock(1_000);
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote_at(&state, "EURGBP", 0.8600, 0.8602, 1_000);
    quote_at(&state, "GBPUSD", 1.25, 1.2502, 1_000);
    let placed = call(
        &state,
        cross_order(Some(&session), "dead-feed", &paper, "EURGBP", 0.1),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK);
    let position = position_id(&state, &session, &paper).await;

    // No tick arrives anywhere; only wall time passes past the 120 s limit.
    state.set_clock(1_121);
    let refused = close_position(&state, &session, &paper, &position).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let payload = body(refused).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("GBPUSD"), "{message}");
    let balance = body(
        call(
            &state,
            account_get(
                &session,
                &paper,
                &format!("/api/trading/accounts/{paper}/balance"),
            ),
        )
        .await,
    )
    .await;
    let unpriced = balance["balance"]["unpriced"].as_array().expect("unpriced");
    assert_eq!(unpriced, &vec![Value::from("EURGBP")], "{balance}");
}

/// 70.20: a closed cross trade through the HTTP routes values its net at the
/// converter rate of the close, twice at two different rates so a 1.0 or an
/// entry-time rate fails it.
#[tokio::test]
async fn a_closed_cross_trade_net_uses_the_converter_at_close() {
    for close_rate in [1.25_f64, 1.31_f64] {
        let state = state().await.with_clock(1_000);
        let session = login(&state).await;
        let paper = create_paper(&state, &session).await;
        quote_at(&state, "EURGBP", 0.8600, 0.8602, 1_000);
        quote_at(&state, "GBPUSD", 1.20, 1.2002, 1_000);
        let placed = call(
            &state,
            cross_order(Some(&session), "cross-e2e", &paper, "EURGBP", 0.1),
        )
        .await;
        assert_eq!(placed.status(), StatusCode::OK);
        let position = position_id(&state, &session, &paper).await;

        quote_at(&state, "EURGBP", 0.8650, 0.8652, 2_000);
        quote_at(&state, "GBPUSD", close_rate, close_rate + 0.0002, 2_000);
        ocd::paper::tick(&state, "EURGBP", 0.8650, 0.8652, 2_000).await;
        state.set_clock(2_000);
        let closed = close_position(&state, &session, &paper, &position).await;
        assert_eq!(closed.status(), StatusCode::OK);

        let trades = body(
            call(
                &state,
                request(
                    Method::GET,
                    &format!("/api/journal/trades?accounts={paper}"),
                    None,
                    Some(&session),
                ),
            )
            .await,
        )
        .await;
        let trade = &trades["trades"][0];
        assert_eq!(trade["symbol"], "EURGBP", "{trades}");
        assert_eq!(trade["status"], "closed", "{trades}");
        // 48 ticks x 10 x 0.1 lot = GBP 48; valued at the close midpoint.
        let expected = 48.0 * 10.0 * 0.1 * (close_rate + 0.0001);
        let net = trade["net"].as_f64().expect("net");
        assert!(
            (net - expected).abs() < 1e-6,
            "rate {close_rate}: net {net} != {expected}"
        );
    }
}

/// 70.20: modify refuses the same missing contract spec as place, naming the
/// symbol instead of skipping the gate.
#[tokio::test]
async fn modify_without_a_contract_spec_is_refused_by_name() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let mut place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "spec-missing",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "limit",
            "lots": 0.1,
            "price": 1.09,
        })),
        Some(&session),
    );
    place
        .headers_mut()
        .insert("x-ocd-account", paper.parse().expect("header"));
    let placed = call(&state, place).await;
    assert_eq!(placed.status(), StatusCode::OK);
    let order_id = body(placed).await["order"]["order_id"]
        .as_str()
        .expect("order")
        .to_owned();

    let restarted = AppState::new(state.pool.clone(), "secret").with_trading_idle(60);
    let patched = call(
        &restarted,
        account_patch(
            &session,
            &paper,
            &format!("/api/trading/orders/{order_id}"),
            json!({"stop": 1.08}),
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::BAD_REQUEST);
    let payload = body(patched).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("no contract spec for EURUSD"), "{message}");
}

/// 70.20: the modify route refuses a wrong-side stop and an off-grid price.
#[tokio::test]
async fn modify_refuses_a_wrong_side_stop_and_an_off_grid_price() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let mut place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "modify-sides",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "limit",
            "lots": 0.1,
            "price": 1.09,
        })),
        Some(&session),
    );
    place
        .headers_mut()
        .insert("x-ocd-account", paper.parse().expect("header"));
    let placed = call(&state, place).await;
    assert_eq!(placed.status(), StatusCode::OK);
    let order_id = body(placed).await["order"]["order_id"]
        .as_str()
        .expect("order")
        .to_owned();

    let wrong_side = call(
        &state,
        account_patch(
            &session,
            &paper,
            &format!("/api/trading/orders/{order_id}"),
            json!({"stop": 1.10}),
        ),
    )
    .await;
    assert_eq!(wrong_side.status(), StatusCode::BAD_REQUEST);
    let payload = body(wrong_side).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("stop"), "{message}");

    let off_grid = call(
        &state,
        account_patch(
            &session,
            &paper,
            &format!("/api/trading/orders/{order_id}"),
            json!({"price": 1.09005}),
        ),
    )
    .await;
    assert_eq!(off_grid.status(), StatusCode::BAD_REQUEST);
    let payload = body(off_grid).await;
    let message = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("tick"), "{message}");
}

/// 72.1: an adapter that cannot modify protection or close a part says so by
/// a named error; the routes never call the adapter for a capability it lacks.
struct NoParts {
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl oc_core::broker::BrokerAdapter for NoParts {
    fn test_connection(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn capabilities(&self) -> oc_core::broker::Capabilities {
        oc_core::broker::Capabilities {
            mode: oc_core::broker::AccountingMode::Hedging,
            partial_close: false,
            modify_sl_tp: false,
            delivery: oc_core::broker::Delivery::Stream,
            history_depth_days: 1,
            rate_limits: oc_core::broker::RateLimits {
                per_second: 0,
                per_minute: 0,
            },
            account_metrics: false,
            read_only: false,
        }
    }
    fn accounts(&self) -> Vec<oc_core::broker::Account> {
        vec![oc_core::broker::Account {
            id: "venue-1".to_owned(),
            label: "Venue".to_owned(),
            currency: "USD".to_owned(),
            mode: oc_core::broker::AccountingMode::Hedging,
        }]
    }
    fn balance(&self, _: &str) -> Option<oc_core::broker::Balance> {
        None
    }
    fn positions(&self, _: &str) -> Vec<oc_core::broker::Position> {
        vec![oc_core::broker::Position {
            id: "p1".to_owned(),
            symbol: "EURUSD".to_owned(),
            side: oc_core::broker::Side::Buy,
            lots: 1.0,
            entry: 1.1,
            stop: Some(1.09),
            take: None,
            opened_at: 1,
        }]
    }
    fn orders(&self, _: &str) -> Vec<oc_core::broker::Order> {
        Vec::new()
    }
    fn place(
        &mut self,
        _: &str,
        _: &oc_core::broker::OrderIntent,
        _: &str,
    ) -> Result<oc_core::broker::PlaceAck, oc_core::broker::BrokerError> {
        unimplemented!("not used")
    }
    fn modify(
        &mut self,
        _: &str,
        _: &str,
        _: &oc_core::broker::OrderPatch,
    ) -> Result<(), oc_core::broker::BrokerError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(oc_core::broker::BrokerError::NotSupported)
    }
    fn cancel(&mut self, _: &str, _: &str) -> Result<(), oc_core::broker::BrokerError> {
        Err(oc_core::broker::BrokerError::NotSupported)
    }
    fn close(
        &mut self,
        _: &str,
        _: &oc_core::broker::PartClose,
    ) -> Result<(), oc_core::broker::BrokerError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(oc_core::broker::BrokerError::NotSupported)
    }
    fn events(&mut self) -> Vec<oc_core::broker::BrokerEvent> {
        Vec::new()
    }
    fn on_tick(&mut self, _: &str, _: f64, _: f64) {}
}

#[tokio::test]
async fn a_missing_capability_answers_a_named_error_before_the_adapter() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use ocd::{accounts::AdapterFactory, secrets::SecretStore};

    let pool = open_memory().await.expect("db");
    let calls = Arc::new(AtomicUsize::new(0));
    let factory_calls = calls.clone();
    let factory: AdapterFactory = Arc::new(move |_, _| {
        Ok(Box::new(NoParts {
            calls: factory_calls.clone(),
        }))
    });
    let state = AppState::new(pool.clone(), "secret")
        .with_trading_idle(60)
        .with_symbol_spec("EURUSD", SPEC)
        .with_secrets(Some(Arc::new(SecretStore::for_tests([8_u8; 32], pool))))
        .with_adapters(Some(factory));
    let session = login(&state).await;
    let unlock = pin_and_unlock(&state, &session).await;
    let (status, created) = create_account(
        &state,
        &session,
        "fake",
        "demo",
        json!({"tradingEnabled": true, "credential": "pw"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    let call_with = |method: Method, uri: &str, body: Value| {
        let mut req = request(method, uri, Some(body), Some(&session));
        req.headers_mut().append(
            header::COOKIE,
            format!("ocd_trading={unlock}").parse().expect("cookie"),
        );
        req.headers_mut()
            .insert("x-ocd-account", id.parse().expect("header"));
        req
    };

    let modify = call(
        &state,
        call_with(
            Method::PATCH,
            "/api/trading/orders/p1",
            json!({"stop": 1.08}),
        ),
    )
    .await;
    let status = modify.status();
    let payload = body(modify).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
    assert_eq!(
        payload["error"]["code"], "capability_not_supported",
        "{payload}"
    );

    let close = call(
        &state,
        call_with(
            Method::POST,
            "/api/trading/positions/p1/close",
            json!({"lots": 0.5}),
        ),
    )
    .await;
    let status = close.status();
    let payload = body(close).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
    assert_eq!(
        payload["error"]["code"], "capability_not_supported",
        "{payload}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "the adapter was called");

    // 72.1 reviewer: modify_sl_tp=false refuses only stop/take changes, not a
    // price or lots amend; that reaches the adapter (which here says no).
    let price_only = call(
        &state,
        call_with(
            Method::PATCH,
            "/api/trading/orders/p1",
            json!({"price": 1.11}),
        ),
    )
    .await;
    let payload = body(price_only).await;
    assert_eq!(
        payload["error"]["code"], "capability_not_supported",
        "{payload}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "price-only modify was blocked"
    );

    // Invalid amounts are refused before the adapter.
    let zero_close = call(
        &state,
        call_with(
            Method::POST,
            "/api/trading/positions/p1/close",
            json!({"lots": 0.0}),
        ),
    )
    .await;
    let status = zero_close.status();
    let payload = body(zero_close).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
    assert_eq!(payload["error"]["code"], "bad_request", "{payload}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "invalid close reached the adapter"
    );
}

/// 73.21c: paper trading keeps the full key unchanged.
#[tokio::test]
async fn a_long_key_is_unchanged_on_paper() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let long_key = "p".repeat(73);
    let body = json!({
        "idempotencyKey": long_key,
        "symbol": "EURUSD",
        "side": "buy",
        "kind": "limit",
        "lots": 0.1,
        "price": 1.09
    });
    let place = || {
        let mut req = request(
            Method::POST,
            "/api/trading/orders",
            Some(body.clone()),
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    };

    let first = call(&state, place()).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first = body_json(first).await;
    let second = call(&state, place()).await;
    assert_eq!(second.status(), StatusCode::OK);
    let second = body_json(second).await;
    assert_eq!(first["order"]["order_id"], second["order"]["order_id"]);

    let mut listed = request(
        Method::GET,
        &format!("/api/trading/accounts/{paper}/orders"),
        None,
        Some(&session),
    );
    listed
        .headers_mut()
        .insert("x-ocd-account", paper.parse().expect("header"));
    let response = call(&state, listed).await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload = body_json(response).await;
    let orders = payload["orders"].as_array().expect("orders");
    assert_eq!(orders.len(), 1, "{payload}");
    assert_eq!(orders[0]["idempotency_key"], json!(long_key));
}

/// 77.1 — close, partial close, SL/TP and cancel accept an idempotency key of
/// at most 50 characters and refuse a longer one before touching the broker.
#[tokio::test]
async fn broker_action_keys_are_capped_at_fifty_characters() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    let long = "k".repeat(51);

    let close = call(
        &state,
        account_patch(
            &session,
            &paper,
            &format!("/api/trading/orders/{long}"),
            json!({"stop": 1.1, "idempotencyKey": long}),
        ),
    )
    .await;
    assert_eq!(close.status(), StatusCode::BAD_REQUEST);
    let payload = body(close).await;
    assert!(
        payload["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("50"),
        "{payload}"
    );

    let close_position_call = call(&state, {
        let mut req = request(
            Method::POST,
            "/api/trading/positions/p1/close",
            Some(json!({"lots": 0.1, "idempotencyKey": long})),
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(close_position_call.status(), StatusCode::BAD_REQUEST);
    let payload = body(close_position_call).await;
    assert!(
        payload["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("50"),
        "{payload}"
    );

    let cancel = call(&state, {
        let mut req = request(
            Method::DELETE,
            "/api/trading/orders/o1",
            None,
            Some(&session),
        );
        req.headers_mut()
            .insert("x-ocd-account", paper.parse().expect("header"));
        req.headers_mut()
            .insert("x-idempotency-key", long.parse().expect("header"));
        req
    })
    .await;
    assert_eq!(cancel.status(), StatusCode::BAD_REQUEST);
    let payload = body(cancel).await;
    assert!(
        payload["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("50"),
        "{payload}"
    );
}

/// 77.1 — an explicit clear removes the stop/take instead of silently
/// leaving the old level on the position.
#[tokio::test]
async fn an_explicit_clear_removes_position_protection() {
    let state = state().await;
    let session = login(&state).await;
    let paper = create_paper(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let placed = call(
        &state,
        order(Some(&session), "clear-1", &paper, "EURUSD", 0.1),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK);
    let id = position_id(&state, &session, &paper).await;
    let patched = call(
        &state,
        account_patch(
            &session,
            &paper,
            &format!("/api/trading/orders/{id}"),
            json!({"clearStop": true, "clearTake": true, "idempotencyKey": "clear-2"}),
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK, "{}", body(patched).await);
    let positions = body(
        call(
            &state,
            account_get(
                &session,
                &paper,
                &format!("/api/trading/accounts/{paper}/positions"),
            ),
        )
        .await,
    )
    .await;
    let row = &positions["positions"][0];
    assert!(row["stop"].is_null(), "{row}");
    assert!(row["take"].is_null(), "{row}");
}

async fn body_json(response: Response) -> Value {
    let status = response.status();
    let raw = body(response).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    raw
}

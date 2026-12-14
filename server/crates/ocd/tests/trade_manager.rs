//! 44.3 — the trade manager runtime on the paper broker.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use oc_core::broker::PaperBroker;
use oc_core::journal::SymbolSpec;
use ocd::{broker::BrokerStore, db::open_memory, paper, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const SPEC: SymbolSpec = SymbolSpec {
    tick_size: 0.0001,
    tick_value: 10.0,
    contract_size: 100_000.0,
    swap: None,
};

fn request(method: Method, uri: &str, body: Option<Value>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    ocd::app(state.clone())
        .oneshot(request)
        .await
        .expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn cookie(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| {
            let pair = value.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_owned())
        })
}

async fn state() -> AppState {
    AppState::new(open_memory().await.expect("db"), "secret")
        .with_trading_idle(60)
        .with_symbol_spec("EURUSD", SPEC)
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"password": "secret"})),
            None,
        ),
    )
    .await;
    cookie(&response, "ocd_session").expect("session")
}

async fn paper_account(state: &AppState, session: &str) -> String {
    let created = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Paper",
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
    body(created).await["id"].as_str().expect("id").to_owned()
}

fn quote(state: &AppState, symbol: &str, bid: f64, ask: f64) {
    state.announce(ocd::ServerEvent::Tick {
        instrument: symbol.to_owned(),
        bid,
        ask,
        ts: 1_000,
    });
}

/// The reference plan: partials on 1R and 2R, BE on 0.8R, take on 3R.
fn plan(trail: bool) -> Value {
    json!({
        "take": {"r": 3},
        "partials": [{"r": 1, "share": 0.333333}, {"r": 2, "share": 0.333333}],
        "be": {"triggerR": if trail { 5.0 } else { 0.8 }, "moveToR": 0},
        "trailStop": if trail { json!({"stepR": 1}) } else { Value::Null }
    })
}

async fn place(state: &AppState, session: &str, account: &str, plan: Value) -> StatusCode {
    let mut request = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "managed",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 1.0,
            "stop": 1.095,
            "plan": plan
        })),
        Some(session),
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    call(state, request).await.status()
}

async fn position_lots(state: &AppState, session: &str, account: &str) -> Vec<Value> {
    let mut request = request(
        Method::GET,
        &format!("/api/trading/accounts/{account}/positions"),
        None,
        Some(session),
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let payload = body(call(state, request).await).await;
    payload["positions"].as_array().expect("positions").clone()
}

async fn manager_state(state: &AppState) -> Value {
    let stored: String = sqlx::query_scalar("SELECT state FROM trade_manager LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("manager row");
    serde_json::from_str(&stored).expect("state")
}

#[tokio::test]
async fn partials_and_break_even_move_the_broker() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    assert_eq!(
        place(&state, &session, &account, plan(false)).await,
        StatusCode::OK
    );

    // 1R: close a third and move the stop to break-even.
    paper::tick(&state, "EURUSD", 1.106, 1.1061, 2_000).await;
    let positions = position_lots(&state, &session, &account).await;
    assert_eq!(positions.len(), 1);
    assert!((positions[0]["lots"].as_f64().unwrap() - 0.67).abs() < 1e-6);
    assert!((positions[0]["stop"].as_f64().unwrap() - 1.1002).abs() < 1e-9);

    // 2R: the second partial leaves a third.
    paper::tick(&state, "EURUSD", 1.111, 1.1111, 3_000).await;
    let positions = position_lots(&state, &session, &account).await;
    assert!((positions[0]["lots"].as_f64().unwrap() - 0.34).abs() < 1e-6);

    // A restart in the middle does not repeat the close that already happened.
    let restarted = AppState::new(state.pool.clone(), "secret").with_symbol_spec("EURUSD", SPEC);
    paper::tick(&restarted, "EURUSD", 1.106, 1.1061, 4_000).await;
    let positions = position_lots(&restarted, &session, &account).await;
    assert!((positions[0]["lots"].as_f64().unwrap() - 0.34).abs() < 1e-6);

    // The take closes the rest and the trade leaves the active list.
    paper::tick(&restarted, "EURUSD", 1.116, 1.1161, 5_000).await;
    assert!(position_lots(&restarted, &session, &account)
        .await
        .is_empty());
    let active = call(
        &restarted,
        request(Method::GET, "/api/trading/manager", None, Some(&session)),
    )
    .await;
    assert!(body(active).await["trades"]
        .as_array()
        .expect("trades")
        .is_empty());
}

#[tokio::test]
async fn the_trailing_stop_follows_and_never_loosens() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);

    // No partials and a break-even high enough that only the trail moves.
    let mut trailing = plan(true);
    trailing["partials"] = json!([]);
    assert_eq!(
        place(&state, &session, &account, trailing).await,
        StatusCode::OK
    );

    // risk = 0.0052, so `best - 1R` walks the stop up behind the price.
    paper::tick(&state, "EURUSD", 1.106, 1.1061, 2_000).await;
    let positions = position_lots(&state, &session, &account).await;
    assert!((positions[0]["stop"].as_f64().unwrap() - 1.1008).abs() < 1e-9);

    paper::tick(&state, "EURUSD", 1.108, 1.1081, 3_000).await;
    let positions = position_lots(&state, &session, &account).await;
    assert!((positions[0]["stop"].as_f64().unwrap() - 1.1028).abs() < 1e-9);

    // A retrace never drags the stop back.
    paper::tick(&state, "EURUSD", 1.104, 1.1041, 4_000).await;
    let positions = position_lots(&state, &session, &account).await;
    assert!((positions[0]["stop"].as_f64().unwrap() - 1.1028).abs() < 1e-9);

    // And the trailed stop is a real broker stop: reaching it closes the trade.
    paper::tick(&state, "EURUSD", 1.1027, 1.1028, 5_000).await;
    assert!(position_lots(&state, &session, &account).await.is_empty());
}

#[tokio::test]
async fn a_refused_stop_move_is_retried_only_after_the_next_tick() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    quote(&state, "EURUSD", 1.1000, 1.1002);
    let mut trailing = plan(true);
    trailing["partials"] = json!([]);
    assert_eq!(
        place(&state, &session, &account, trailing).await,
        StatusCode::OK
    );

    // Break the broker under the manager: the position is gone, so `modify`
    // refuses the trailing stop, exactly like a platform freeze level.
    let store = BrokerStore::new(state.pool.clone());
    let empty = PaperBroker::hedging(&account, "Paper", 10_000.0);
    store.save(&account, &empty).await.expect("save");
    state.paper().insert(&account, empty).await;

    paper::tick(&state, "EURUSD", 1.106, 1.1061, 2_000).await;
    let refused = manager_state(&state).await;
    assert_eq!(
        refused["pending"],
        Value::Null,
        "the refused move is dropped"
    );
    assert_eq!(refused["step"], 2, "MoveStop then Rejected");
    assert_eq!(refused["stop"], 1.095, "the stop did not move");

    paper::tick(&state, "EURUSD", 1.106, 1.1061, 3_000).await;
    let retried = manager_state(&state).await;
    assert_eq!(retried["step"], 4, "a fresh attempt only on the next tick");
    assert_eq!(retried["stop"], 1.095);
}

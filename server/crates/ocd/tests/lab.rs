//! 52.1 — the lab account model (docs/ROADMAP.md → 52).
//!
//! Three claims: a lab account stores its purpose, costs and limits and hands
//! them back unchanged; a paper account that predates the model reads as a
//! plain active human account; and a limit that is breached refuses the order
//! by name, with a total-drawdown breach pausing the account and writing the
//! reason to the journal.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use oc_core::journal::SymbolSpec;
use ocd::{db::open_memory, AppState, ServerEvent};
use serde_json::{json, Value};
use tower::ServiceExt;

const SPEC: SymbolSpec = SymbolSpec {
    tick_size: 0.0001,
    tick_value: 10.0,
    contract_size: 100_000.0,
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
        .with_symbol_spec("GBPUSD", SPEC)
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

async fn create(state: &AppState, token: &str, payload: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(Method::POST, "/api/accounts", Some(payload), Some(token)),
    )
    .await;
    let status = response.status();
    (status, body(response).await)
}

fn quote(state: &AppState, symbol: &str, bid: f64, ask: f64) {
    state.announce(ServerEvent::Tick {
        instrument: symbol.to_owned(),
        bid,
        ask,
        ts: 1_000,
    });
}

fn order(token: &str, key: &str, account: &str, symbol: &str, lots: f64) -> Request<Body> {
    let mut request = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": key,
            "symbol": symbol,
            "side": "buy",
            "kind": "market",
            "lots": lots,
        })),
        Some(token),
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn lab_limits(limits: Value) -> Value {
    json!({
        "label": "Idea: London breakout",
        "platform": "paper",
        "mode": "demo",
        "startingBalance": 10_000.0,
        "currency": "USD",
        "accounting": "netting",
        "tags": ["idea", "fx"],
        "description": "One week of the 07:00 range break.",
        "goal": "does the breakout survive the London open",
        "hypothesis": "the first hour continues the opening range",
        "leverage": 30.0,
        "costModel": {
            "spread": "fixed",
            "spreadPips": 1.2,
            "commissionPerLot": 7.0,
            "swap": true,
            "slippagePips": 0.3
        },
        "limits": limits,
        "kind": "strategy",
        "status": "active",
    })
}

#[tokio::test]
async fn a_lab_account_round_trips_every_field() {
    let state = state().await;
    let token = login(&state).await;
    let limits = json!({
        "maxDailyLoss": 300.0,
        "maxTotalDrawdown": 1_000.0,
        "maxOpenPositions": 2,
        "maxLots": 1.5,
        "allowedSymbols": ["EURUSD", "GBPUSD"],
        "tradingHours": { "from": "07:00", "to": "16:00" }
    });
    let (status, created) = create(&state, &token, lab_limits(limits.clone())).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["description"], "One week of the 07:00 range break.");
    assert_eq!(created["goal"], "does the breakout survive the London open");
    assert_eq!(
        created["hypothesis"],
        "the first hour continues the opening range"
    );
    assert_eq!(created["leverage"], 30.0);
    assert_eq!(created["costModel"]["spread"], "fixed");
    assert_eq!(created["costModel"]["spreadPips"], 1.2);
    assert_eq!(created["costModel"]["commissionPerLot"], 7.0);
    assert_eq!(created["costModel"]["swap"], true);
    assert_eq!(created["costModel"]["slippagePips"], 0.3);
    assert_eq!(created["limits"], limits);
    assert_eq!(created["kind"], "strategy");
    assert_eq!(created["status"], "active");
    assert!(created["finishedAt"].is_null());

    // The row, not only the response.
    let one = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(one["goal"], "does the breakout survive the London open");
    assert_eq!(one["limits"], limits);
    assert_eq!(one["costModel"]["commissionPerLot"], 7.0);

    let list = body(
        call(
            &state,
            request(Method::GET, "/api/accounts", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(list[0]["kind"], "strategy");

    // An unknown kind is refused: the column is a fixed set, not free text.
    let (status, refused) = create(&state, &token, {
        let mut payload = lab_limits(json!({}));
        payload["kind"] = json!("robot");
        payload
    })
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
}

#[tokio::test]
async fn an_old_paper_account_reads_with_the_model_defaults() {
    let state = state().await;
    let token = login(&state).await;

    // A row written by 44.2: the columns the lab model added have no value.
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, tags, created_at) \
         VALUES ('old-paper', 'Old idea', 'paper', 'demo', '[]', 1)",
    )
    .execute(&state.pool)
    .await
    .expect("insert");
    let old = body(
        call(
            &state,
            request(Method::GET, "/api/accounts/old-paper", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(old["kind"], "human", "{old}");
    assert_eq!(old["status"], "active", "{old}");
    assert_eq!(old["description"], "");
    assert_eq!(old["goal"], "");
    assert_eq!(old["hypothesis"], "");
    assert_eq!(old["leverage"], 0.0);
    assert_eq!(old["costModel"]["spread"], "fixed");
    assert_eq!(old["costModel"]["swap"], true);
    assert_eq!(old["limits"]["maxLots"], Value::Null);
    assert_eq!(old["limits"]["allowedSymbols"], json!([]));

    // A paper account created without lab fields is the same shape.
    let (status, created) = create(
        &state,
        &token,
        json!({
            "label": "Plain paper",
            "platform": "paper",
            "mode": "demo",
            "startingBalance": 1_000.0
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["kind"], "human");
    assert_eq!(created["status"], "active");
    assert_eq!(created["limits"]["maxDailyLoss"], Value::Null);
}

#[tokio::test]
async fn a_limit_breach_names_the_limit_and_trips_nothing() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(
        &state,
        &token,
        lab_limits(json!({
            "maxLots": 1.0,
            "maxOpenPositions": 1,
            "allowedSymbols": ["EURUSD"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.0999, 1.1000);
    quote(&state, "GBPUSD", 1.2700, 1.2701);

    // Too big, wrong symbol, then a good one that uses the position slot.
    let response = call(&state, order(&token, "l1", &id, "EURUSD", 2.0)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let refused = body(response).await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("maxLots"),
        "{refused}"
    );
    assert_eq!(refused["error"]["code"], "limit_breach", "{refused}");

    let refused = body(call(&state, order(&token, "l2", &id, "GBPUSD", 0.5)).await).await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("allowedSymbols"),
        "{refused}"
    );

    let ok = call(&state, order(&token, "l3", &id, "EURUSD", 0.5)).await;
    assert_eq!(ok.status(), StatusCode::OK, "{:?}", body(ok).await);

    let refused = body(call(&state, order(&token, "l4", &id, "EURUSD", 0.5)).await).await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("maxOpenPositions"),
        "{refused}"
    );

    // Nothing was paused by a refusal.
    let one = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(one["status"], "active");
}

#[tokio::test]
async fn a_total_drawdown_breach_pauses_the_account_and_writes_the_reason() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(
        &state,
        &token,
        lab_limits(json!({
            "maxTotalDrawdown": 500.0,
            "maxOpenPositions": 5
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "d1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);

    // 1 lot × 1000 pips down = −10 000 on 100 000 notional: well past the 500.
    quote(&state, "EURUSD", 0.9999, 1.0000);
    let refused = body(call(&state, order(&token, "d2", &id, "EURUSD", 0.1)).await).await;
    assert_eq!(refused["error"]["code"], "limit_breach", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("maxTotalDrawdown"),
        "{refused}"
    );

    let one = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(one["status"], "paused", "{one}");
    assert!(
        one["statusReason"]
            .as_str()
            .unwrap_or_default()
            .contains("maxTotalDrawdown"),
        "{one}"
    );

    // Paused is sticky: the next order does not reach the broker at all.
    let refused = body(call(&state, order(&token, "d3", &id, "EURUSD", 0.1)).await).await;
    assert_eq!(refused["error"]["code"], "account_paused", "{refused}");

    let journal: Vec<(String, String)> =
        sqlx::query_as("SELECT kind, body FROM lab_journal WHERE account_id = ? ORDER BY id")
            .bind(&id)
            .fetch_all(&state.pool)
            .await
            .expect("journal");
    assert_eq!(journal.len(), 1, "{journal:?}");
    assert_eq!(journal[0].0, "pause");
    assert!(journal[0].1.contains("maxTotalDrawdown"), "{journal:?}");
}

fn account_request(
    token: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
    account: &str,
) -> Request<Body> {
    let mut request = request(method, uri, body, Some(token));
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn limit_order(token: &str, key: &str, account: &str, symbol: &str, lots: f64) -> Request<Body> {
    let mut request = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": key,
            "symbol": symbol,
            "side": "buy",
            "kind": "limit",
            "lots": lots,
            // Below the market, so it rests instead of filling.
            "price": 1.0000,
        })),
        Some(token),
    );
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

/// A closed loss is realized money: the balance has to fall with it, or the
/// drawdown limit would read a loss that no longer exists (reviewer finding).
#[tokio::test]
async fn closing_a_loser_does_not_reset_the_drawdown_guard() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(
        &state,
        &token,
        lab_limits(json!({
            "maxTotalDrawdown": 450.0,
            "maxOpenPositions": 5
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "c1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);

    let positions = body(
        call(
            &state,
            account_request(
                &token,
                Method::GET,
                &format!("/api/trading/accounts/{id}/positions"),
                None,
                &id,
            ),
        )
        .await,
    )
    .await;
    let position = positions["positions"][0]["id"]
        .as_str()
        .expect("position id")
        .to_owned();

    // The book moves against the position, then it is closed at that price:
    // −500 realized on a 10 000 balance.
    ocd::paper::tick(&state, "EURUSD", 1.0950, 1.0951, 2_000).await;
    let mut close = request(
        Method::POST,
        &format!("/api/trading/positions/{position}/close"),
        Some(json!({})),
        Some(&token),
    );
    close
        .headers_mut()
        .insert("x-ocd-account", id.parse().expect("header"));
    let closed = call(&state, close).await;
    assert_eq!(closed.status(), StatusCode::OK, "{:?}", body(closed).await);

    let balance = body(
        call(
            &state,
            account_request(
                &token,
                Method::GET,
                &format!("/api/trading/accounts/{id}/balance"),
                None,
                &id,
            ),
        )
        .await,
    )
    .await;
    let money = balance["balance"]["balance"].as_f64().expect("balance");
    assert!((money - 9_500.0).abs() < 0.01, "{balance}");

    // The guard still sees the loss after the position is gone.
    let refused = body(call(&state, order(&token, "c2", &id, "EURUSD", 0.1)).await).await;
    assert_eq!(refused["error"]["code"], "limit_breach", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("maxTotalDrawdown"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_modify_cannot_raise_a_working_order_past_max_lots() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({ "maxLots": 1.0 }))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.0999, 1.1000);

    let placed = call(&state, limit_order(&token, "m1", &id, "EURUSD", 0.5)).await;
    assert_eq!(placed.status(), StatusCode::OK, "{:?}", body(placed).await);
    let orders = body(
        call(
            &state,
            account_request(
                &token,
                Method::GET,
                &format!("/api/trading/accounts/{id}/orders"),
                None,
                &id,
            ),
        )
        .await,
    )
    .await;
    let order_id = orders["orders"][0]["id"]
        .as_str()
        .expect("order id")
        .to_owned();

    let mut raise = request(
        Method::PATCH,
        &format!("/api/trading/orders/{order_id}"),
        Some(json!({ "lots": 5.0 })),
        Some(&token),
    );
    raise
        .headers_mut()
        .insert("x-ocd-account", id.parse().expect("header"));
    let refused = body(call(&state, raise).await).await;
    assert_eq!(refused["error"]["code"], "limit_breach", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("maxLots"),
        "{refused}"
    );

    // A size inside the limit still passes.
    let mut smaller = request(
        Method::PATCH,
        &format!("/api/trading/orders/{order_id}"),
        Some(json!({ "lots": 0.5 })),
        Some(&token),
    );
    smaller
        .headers_mut()
        .insert("x-ocd-account", id.parse().expect("header"));
    let done = call(&state, smaller).await;
    let code = done.status();
    let text = body(done).await;
    assert_eq!(code, StatusCode::OK, "{text}");
}

#[tokio::test]
async fn a_paused_account_never_reaches_the_broker() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, {
        let mut payload = lab_limits(json!({ "maxOpenPositions": 1 }));
        payload["status"] = json!("paused");
        payload
    })
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.0999, 1.1000);

    let refused = body(call(&state, order(&token, "p1", &id, "EURUSD", 0.1)).await).await;
    assert_eq!(refused["error"]["code"], "account_paused", "{refused}");

    let positions = body(
        call(
            &state,
            account_request(
                &token,
                Method::GET,
                &format!("/api/trading/accounts/{id}/positions"),
                None,
                &id,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(positions["positions"], json!([]), "{positions}");
}

#[tokio::test]
async fn a_misspelt_limit_or_an_impossible_hour_is_refused() {
    let state = state().await;
    let token = login(&state).await;

    // A typo must not silently leave the intended cap unenforced.
    let (status, refused) =
        create(&state, &token, lab_limits(json!({ "maxDailyLos": 100.0 }))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    let (status, refused) = create(
        &state,
        &token,
        lab_limits(json!({ "maxLots": 1.0, "tradingHours": { "from": "-1:00", "to": "24:00" } })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("tradingHours"),
        "{refused}"
    );

    // A valid window still round-trips (23:00–07:00 crosses midnight).
    let (status, created) = create(
        &state,
        &token,
        lab_limits(json!({ "tradingHours": { "from": "23:00", "to": "07:00" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
}

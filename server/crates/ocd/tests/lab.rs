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

/// The record and limit tests are about money movement, not friction: a free
/// account keeps their numbers exact.
fn free(mut payload: Value) -> Value {
    payload["costModel"] = json!({});
    payload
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
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, tags, created_at, user_id) \
         VALUES ('old-paper', 'Old idea', 'paper', 'demo', '[]', 1, ?)",
    )
    .bind(owner_id)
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
        free(lab_limits(json!({
            "maxTotalDrawdown": 450.0,
            "maxOpenPositions": 5
        }))),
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

fn balance_op(token: &str, account: &str, kind: &str, amount: f64) -> Request<Body> {
    request(
        Method::POST,
        &format!("/api/accounts/{account}/balance"),
        Some(json!({ "kind": kind, "amount": amount })),
        Some(token),
    )
}

#[tokio::test]
async fn the_equity_curve_matches_the_broker_at_every_row() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, free(lab_limits(json!({})))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "e1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);

    let first = body(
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

    // Ten pips up on one lot: equity 10 090 while the position is open.
    ocd::paper::tick(&state, "EURUSD", 1.1009, 1.1010, 2_000).await;
    ocd::paper::sample_at(&state, 2_000).await;
    let later = body(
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

    let rows: Vec<(String, i64, f64, f64)> = sqlx::query_as(
        "SELECT kind, ts, balance, equity FROM lab_equity WHERE account_id = ? ORDER BY ts",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .expect("equity rows");
    assert!(rows.len() >= 2, "{rows:?}");
    assert_eq!(rows[0].0, "fill", "{rows:?}");
    // The fill is at the ask, the equity at the bid: one pip of spread.
    assert_eq!(rows[0].1, 1_000, "{rows:?}");
    assert!((rows[0].3 - 9_990.0).abs() < 0.01, "{rows:?}");
    let sample = rows.last().expect("sample");
    assert_eq!(sample.0, "sample", "{rows:?}");
    assert!(
        (sample.3 - later["balance"]["equity"].as_f64().expect("equity")).abs() < 0.01,
        "row {sample:?} vs {later}"
    );
    assert!((sample.3 - 10_090.0).abs() < 0.01, "sample {sample:?}");
    assert!(
        first["balance"]["equity"].as_f64().expect("equity") < sample.3,
        "the curve moved with the book: {first} {sample:?}"
    );
}

#[tokio::test]
async fn a_reset_keeps_the_history_and_starts_a_new_period() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["period"], 0);

    let deposited = body(call(&state, balance_op(&token, &id, "deposit", 250.0)).await).await;
    assert_eq!(deposited["period"], 0, "{deposited}");
    let withdrawn = body(call(&state, balance_op(&token, &id, "withdraw", 100.0)).await).await;
    assert_eq!(withdrawn["period"], 0, "{withdrawn}");
    let cash = body(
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
    assert!(
        (cash["balance"]["balance"].as_f64().expect("balance") - 10_150.0).abs() < 0.01,
        "{cash}"
    );

    let reset = body(call(&state, balance_op(&token, &id, "reset", 5_000.0)).await).await;
    assert_eq!(reset["period"], 1, "{reset}");
    let cash = body(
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
    assert!(
        (cash["balance"]["balance"].as_f64().expect("balance") - 5_000.0).abs() < 0.01,
        "{cash}"
    );

    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, period FROM lab_equity WHERE account_id = ? ORDER BY ts, kind",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .expect("rows");
    assert!(
        rows.iter()
            .any(|(kind, period)| kind == "deposit" && *period == 0),
        "the deposit is still there: {rows:?}"
    );
    assert!(
        rows.iter()
            .any(|(kind, period)| kind == "reset" && *period == 1),
        "{rows:?}"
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
    assert_eq!(one["period"], 1, "{one}");
}

#[tokio::test]
async fn a_restart_keeps_the_last_sample_and_resumes_the_interval() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "r1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    ocd::paper::sample_at(&state, 10_000).await;
    // The same second is the same sample, not a second row.
    ocd::paper::sample_at(&state, 10_000).await;

    // A new state over the same database is a restart: the sampler has no
    // memory, the rows do.
    let restarted = AppState::new(state.pool.clone(), "secret")
        .with_trading_idle(60)
        .with_symbol_spec("EURUSD", SPEC);
    ocd::paper::sample_at(&restarted, 10_059).await;

    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT ts FROM lab_equity WHERE account_id = ? AND kind = 'sample' ORDER BY ts",
    )
    .bind(&id)
    .fetch_all(&state.pool)
    .await
    .expect("samples");
    assert_eq!(rows, [10_000, 10_059], "{rows:?}");
    assert!(
        rows.windows(2).all(|pair| pair[1] - pair[0] <= 60),
        "no gap longer than one interval: {rows:?}"
    );
}

/// Two movements in the same second are two movements (reviewer finding):
/// only a sample dedupes on its second.
#[tokio::test]
async fn two_deposits_in_one_second_are_two_rows() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    assert_eq!(
        call(&state, balance_op(&token, &id, "deposit", 10.0))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(&state, balance_op(&token, &id, "deposit", 10.0))
            .await
            .status(),
        StatusCode::OK
    );
    let deposits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM lab_equity WHERE account_id = ? AND kind = 'deposit'",
    )
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .expect("count");
    assert_eq!(deposits, 2, "a second deposit was dropped as a duplicate");
}

#[tokio::test]
async fn a_reset_refuses_an_open_position_and_clears_working_orders() {
    let state = state().await;
    let token = login(&state).await;

    // A position blocks the reset: its PnL would survive into the new period.
    let (status, first) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let id = first["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "x1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    let refused = body(call(&state, balance_op(&token, &id, "reset", 5_000.0)).await).await;
    assert_eq!(refused["error"]["code"], "bad_request", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("close every position"),
        "{refused}"
    );

    // A working order does not block it, and does not survive it.
    let (status, second) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let id = second["id"].as_str().expect("id").to_owned();
    let placed = call(&state, limit_order(&token, "x2", &id, "EURUSD", 0.5)).await;
    assert_eq!(placed.status(), StatusCode::OK, "{:?}", body(placed).await);
    assert_eq!(
        call(&state, balance_op(&token, &id, "reset", 5_000.0))
            .await
            .status(),
        StatusCode::OK
    );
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
    assert_eq!(orders["orders"], json!([]), "{orders}");
}

/// The sampler task itself, not only `sample_at`: a spawned desk writes its
/// first point without a test clock.
#[tokio::test]
async fn the_sampler_writes_a_sample_on_its_first_tick() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "s1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);

    assert_eq!(ocd::paper::SAMPLE_EVERY, std::time::Duration::from_secs(60));
    ocd::paper::spawn(state.clone());
    let mut samples = 0_i64;
    for _ in 0..100 {
        samples = sqlx::query_scalar(
            "SELECT count(*) FROM lab_equity WHERE account_id = ? AND kind = 'sample'",
        )
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
        if samples > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(samples, 1, "the sampler never wrote a row");
}

/// A point belongs to the period open at its own timestamp: a close that
/// happened before a reset is not filed under the new one (reviewer finding).
#[tokio::test]
async fn a_close_before_a_reset_stays_in_the_old_period() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "o1", &id, "EURUSD", 1.0)).await;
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
    let closed = call(
        &state,
        account_request(
            &token,
            Method::POST,
            &format!("/api/trading/positions/{position}/close"),
            Some(json!({})),
            &id,
        ),
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK, "{:?}", body(closed).await);

    let reset = body(call(&state, balance_op(&token, &id, "reset", 5_000.0)).await).await;
    assert_eq!(reset["period"], 1, "{reset}");

    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT kind, period FROM lab_equity WHERE account_id = ? ORDER BY id")
            .bind(&id)
            .fetch_all(&state.pool)
            .await
            .expect("rows");
    let close = rows
        .iter()
        .find(|(kind, _)| kind == "close")
        .expect("close row");
    assert_eq!(close.1, 0, "{rows:?}");
    let reset_row = rows
        .iter()
        .find(|(kind, _)| kind == "reset")
        .expect("reset row");
    assert_eq!(reset_row.1, 1, "{rows:?}");
}

/// 52.3: the account's cost model is what a fill pays, on both sides of the
/// round trip, and a patch reaches the live broker.
#[tokio::test]
async fn the_cost_model_costs_the_fill_exactly_and_a_patch_changes_it() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, {
        let mut payload = lab_limits(json!({}));
        payload["accounting"] = json!("hedging");
        payload
    })
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    quote(&state, "EURUSD", 1.0999, 1.1000);
    let first = body(call(&state, order(&token, "k1", &id, "EURUSD", 1.0)).await).await;
    let fill = first["order"]["filled_price"].as_f64().expect("fill price");
    // Half the 1.2-pip spread on each side of the mid (1.09995), plus 0.3 pip
    // of adverse slippage.
    assert!((fill - 1.10004).abs() < 1e-9, "{first}");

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
    ocd::paper::tick(&state, "EURUSD", 1.0950, 1.0951, 2_000).await;
    let closed = call(
        &state,
        account_request(
            &token,
            Method::POST,
            &format!("/api/trading/positions/{position}/close"),
            Some(json!({})),
            &id,
        ),
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK, "{:?}", body(closed).await);

    // −50.8 pips (spread and slippage on both sides) and 14 of commission.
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
    assert!((money - 9_478.0).abs() < 0.01, "{balance}");

    // A free model is live for the next fill, without a restart.
    let mut patch = request(
        Method::PATCH,
        &format!("/api/accounts/{id}"),
        Some(json!({ "costModel": {} })),
        Some(&token),
    );
    patch
        .headers_mut()
        .insert("x-ocd-account", id.parse().expect("header"));
    let patched = call(&state, patch).await;
    assert_eq!(
        patched.status(),
        StatusCode::OK,
        "{:?}",
        body(patched).await
    );
    quote(&state, "EURUSD", 1.0999, 1.1000);
    let second = body(call(&state, order(&token, "k2", &id, "EURUSD", 1.0)).await).await;
    assert_eq!(second["order"]["filled_price"], 1.1000, "{second}");
}

/// 52.4: the dashboard's two read-only endpoints. The list carries the book's
/// headline, the account page the curve and the positions, so the screen needs
/// no second implementation of either; a fill moves both without a restart.
#[tokio::test]
async fn the_lab_dashboard_answers_the_list_and_the_account_page() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, free(lab_limits(json!({})))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let list = body(
        call(
            &state,
            request(Method::GET, "/api/lab/accounts", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(list[0]["account"]["id"], id.as_str(), "{list}");
    assert_eq!(list[0]["openPositions"], 0, "{list}");
    let equity = list[0]["equity"].as_f64().expect("equity");
    assert!((equity - 10_000.0).abs() < 0.01, "{list}");
    assert!(
        list[0]["drawdown"].as_f64().expect("dd").abs() < 0.01,
        "{list}"
    );

    quote(&state, "EURUSD", 1.1009, 1.1010);
    let opened = call(&state, order(&token, "d1", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    // One lot bought at 1.1010, marked at the 1.1019 bid: +90.
    ocd::paper::tick(&state, "EURUSD", 1.1019, 1.1020, 2_000).await;

    let list = body(
        call(
            &state,
            request(Method::GET, "/api/lab/accounts", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(list[0]["openPositions"], 1, "{list}");
    let equity = list[0]["equity"].as_f64().expect("equity");
    assert!((equity - 10_090.0).abs() < 0.01, "{list}");
    let drawdown = list[0]["drawdown"].as_f64().expect("drawdown");
    assert!((drawdown + 90.0).abs() < 0.01, "{list}");

    let page = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/lab/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(page["positions"][0]["symbol"], "EURUSD", "{page}");
    assert_eq!(page["curve"][0]["kind"], "fill", "{page}");
    let initial = page["initialBalance"].as_f64().expect("initial");
    assert!((initial - 10_000.0).abs() < 0.01, "{page}");

    // A non-paper account has no lab page.
    let (status, other) = create(
        &state,
        &token,
        json!({"label": "cTrader", "platform": "ctrader", "mode": "demo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    let other = other["id"].as_str().expect("id");
    let refused = call(
        &state,
        request(
            Method::GET,
            &format!("/api/lab/accounts/{other}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

/// `POST /api/accounts/{id}/finish` with a closing note.
fn finish(token: &str, account: &str, note: &str) -> Request<Body> {
    request(
        Method::POST,
        &format!("/api/accounts/{account}/finish"),
        Some(json!({ "note": note })),
        Some(token),
    )
}

fn clone_account(token: &str, account: &str, goal: bool) -> Request<Body> {
    request(
        Method::POST,
        &format!("/api/accounts/{account}/clone"),
        Some(json!({ "goal": goal })),
        Some(token),
    )
}

async fn close_position(state: &AppState, token: &str, account: &str, position: &str) {
    let mut close = request(
        Method::POST,
        &format!("/api/trading/positions/{position}/close"),
        Some(json!({})),
        Some(token),
    );
    close
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let closed = call(state, close).await;
    assert_eq!(closed.status(), StatusCode::OK, "{:?}", body(closed).await);
}

/// Round trip one lot on `account`: a filled entry and a close, so the journal
/// and the balance have moved.
async fn trade_once(state: &AppState, token: &str, account: &str, key: &str) {
    quote(state, "EURUSD", 1.0999, 1.1000);
    let opened = call(state, order(token, key, account, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    let positions = body(
        call(
            state,
            account_request(
                token,
                Method::GET,
                &format!("/api/trading/accounts/{account}/positions"),
                None,
                account,
            ),
        )
        .await,
    )
    .await;
    let position = positions["positions"][0]["id"]
        .as_str()
        .expect("position id")
        .to_owned();
    ocd::paper::tick(state, "EURUSD", 1.1009, 1.1010, 2_000).await;
    close_position(state, token, account, &position).await;
}

async fn stats_of(state: &AppState, token: &str, account: &str) -> Value {
    body(
        call(
            state,
            request(
                Method::GET,
                &format!("/api/journal/stats?accounts={account}"),
                None,
                Some(token),
            ),
        )
        .await,
    )
    .await
}

/// 52.5: a finished account keeps its report and refuses every write.
#[tokio::test]
async fn no_write_reaches_a_finished_account_and_its_report_is_frozen() {
    let state = state().await;
    let token = login(&state).await;
    let (_, created) = create(&state, &token, free(lab_limits(json!({})))).await;
    let id = created["id"].as_str().expect("id").to_owned();
    trade_once(&state, &token, &id, "f1").await;

    // An open position is refused by name: the account closes first.
    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&token, "f2", &id, "EURUSD", 1.0)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    let refused = call(&state, finish(&token, &id, "too early")).await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let refusal = body(refused).await;
    assert_eq!(refusal["error"]["code"], "open_positions", "{refusal}");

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
    close_position(&state, &token, &id, &position).await;

    let note = "the London range did not hold";
    let finished = body(call(&state, finish(&token, &id, note)).await).await;
    assert_eq!(finished["status"], "finished", "{finished}");
    assert_eq!(finished["statusReason"], note, "{finished}");
    assert!(finished["finishedAt"].as_i64().is_some(), "{finished}");
    let before = stats_of(&state, &token, &id).await;

    let again = call(&state, finish(&token, &id, note)).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(
        body(again).await["error"]["code"],
        "already_finished",
        "a second finish is refused by name"
    );

    let refused = body(call(&state, order(&token, "f3", &id, "EURUSD", 0.1)).await).await;
    assert_eq!(refused["error"]["code"], "account_finished", "{refused}");
    let deposit = call(&state, balance_op(&token, &id, "deposit", 100.0)).await;
    assert_eq!(
        deposit.status(),
        StatusCode::CONFLICT,
        "the balance is read-only too"
    );

    // Another account trading does not change the finished one's report.
    let (_, other) = create(&state, &token, free(lab_limits(json!({})))).await;
    let other = other["id"].as_str().expect("id").to_owned();
    trade_once(&state, &token, &other, "f4").await;
    assert_eq!(
        stats_of(&state, &token, &id).await,
        before,
        "the report moved"
    );

    // Its trades still export; the archive is what 52.5 keeps.
    let mut export = request(
        Method::POST,
        "/api/journal/export",
        Some(json!({ "format": "csv", "filters": { "accounts": id } })),
        Some(&token),
    );
    export.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/json".parse().expect("header"),
    );
    let exported = call(&state, export).await;
    assert_eq!(exported.status(), StatusCode::OK, "{:?}", exported.status());
}

/// 52.5: a clone is the settings of the source, not its history.
#[tokio::test]
async fn a_clone_copies_the_settings_and_not_the_history() {
    let state = state().await;
    let token = login(&state).await;
    let (status, created) = create(&state, &token, lab_limits(json!({ "maxLots": 2.0 }))).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    trade_once(&state, &token, &id, "k1").await;
    assert!(
        (stats_of(&state, &token, &id).await["stats"]["count"]
            .as_i64()
            .expect("count"))
            > 0
    );

    let cloned = body(call(&state, clone_account(&token, &id, true)).await).await;
    let copy = cloned["id"].as_str().expect("id").to_owned();
    assert_ne!(copy, id, "{cloned}");
    for field in [
        "description",
        "hypothesis",
        "leverage",
        "kind",
        "costModel",
        "limits",
        "groupName",
        "tags",
    ] {
        assert_eq!(cloned[field], created[field], "{field}: {cloned}");
    }
    assert_eq!(cloned["goal"], created["goal"], "{cloned}");
    assert_eq!(cloned["status"], "active", "{cloned}");
    assert!(cloned["label"]
        .as_str()
        .unwrap_or_default()
        .contains("clone"));

    let history = stats_of(&state, &token, &copy).await;
    assert_eq!(history["stats"]["count"], 0, "{history}");
    let page = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/lab/accounts/{copy}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert!(page["positions"].as_array().expect("positions").is_empty());
    // The clone starts from the source's funded amount, not its PnL.
    let balance = page["initialBalance"].as_f64().expect("initial");
    assert!((balance - 10_000.0).abs() < 0.01, "{page}");

    // Without the flag the goal text is not carried over.
    let bare = body(call(&state, clone_account(&token, &id, false)).await).await;
    assert_eq!(bare["goal"], "", "{bare}");

    // A finished source clones too: opening a new round is the point.
    let finished = body(call(&state, finish(&token, &id, "done")).await).await;
    assert_eq!(finished["status"], "finished", "{finished}");
    let after = call(&state, clone_account(&token, &id, false)).await;
    assert_eq!(after.status(), StatusCode::OK, "a finished account clones");
}

/// 52.6: an MCP token is an agent. Mint one with the trade scope: the session
/// pins a trading PIN, unlocks and creates the token.
async fn pin_trading(state: &AppState) {
    let cookie = login(state).await;
    let pinned = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(pinned.status(), StatusCode::OK);
}

async fn mint(state: &AppState, label: &str) -> String {
    let cookie = login(state).await;
    let unlocked = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&cookie),
        ),
    )
    .await;
    let trading = unlocked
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
    let mut mint = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": label,
            "scopes": ["read", "journal", "trade"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"],
        })),
        None,
    );
    mint.headers_mut().insert(
        header::COOKIE,
        format!("ocd_session={cookie}; ocd_trading={trading}")
            .parse()
            .expect("header"),
    );
    let payload = body(call(state, mint).await).await;
    payload["token"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| panic!("{payload}"))
}

async fn mcp_tool(state: &AppState, token: &str, name: &str, args: Value) -> Value {
    let rpc = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": name, "arguments": args },
    });
    let mut rpc_request = request(Method::POST, "/mcp", Some(rpc), None);
    rpc_request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    body(call(state, rpc_request).await).await
}

/// The tool's text block, parsed.
fn payload(response: &Value) -> Value {
    assert!(response.get("error").is_none(), "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).expect("json payload")
}

/// 52.6: a token creates, reads and finishes only its own lab accounts, and
/// the audit names the agent.
#[tokio::test]
async fn a_token_owns_its_lab_accounts_and_the_audit_names_it() {
    let state = state().await;
    pin_trading(&state).await;
    let agent = mint(&state, "agent-a").await;
    let other = mint(&state, "agent-b").await;

    let created = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_create",
            json!({
                "label": "Agent round",
                "startingBalance": 10_000.0,
                "description": "the breakout on London",
                "costModel": { "spreadPips": 1.2, "commissionPerLot": 7.0, "slippagePips": 0.3 },
                "limits": { "maxLots": 1.0 },
            }),
        )
        .await,
    );
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["kind"], "agent", "{created}");
    assert_eq!(created["platform"], "paper", "{created}");

    let mine = payload(&mcp_tool(&state, &agent, "lab_list", json!({})).await);
    assert_eq!(mine.as_array().expect("rows").len(), 1, "{mine}");
    let theirs = payload(&mcp_tool(&state, &other, "lab_list", json!({})).await);
    assert_eq!(theirs.as_array().expect("rows").len(), 0, "{theirs}");

    // Another token's account is indistinguishable from a missing one.
    let refused = payload(&mcp_tool(&state, &other, "lab_get", json!({ "id": id })).await);
    assert_eq!(refused["error"]["code"], "not_found", "{refused}");
    let refused = payload(&mcp_tool(&state, &other, "lab_finish", json!({ "id": id })).await);
    assert_eq!(refused["error"]["code"], "not_found", "{refused}");

    // The owner's HTTP path can trade it; the agent then reads the result.
    let cookie = login(&state).await;
    quote(&state, "EURUSD", 1.0999, 1.1000);
    let opened = call(&state, order(&cookie, "m1", &id, "EURUSD", 0.5)).await;
    assert_eq!(opened.status(), StatusCode::OK, "{:?}", body(opened).await);
    let positions = body(
        call(
            &state,
            account_request(
                &cookie,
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
    ocd::paper::tick(&state, "EURUSD", 1.1009, 1.1010, 2_000).await;
    close_position(&state, &cookie, &id, &position).await;

    let stats = payload(&mcp_tool(&state, &agent, "lab_stats", json!({ "id": id })).await);
    assert_eq!(stats["stats"]["count"], 1, "{stats}");
    let equity = payload(&mcp_tool(&state, &agent, "lab_equity", json!({ "id": id })).await);
    let curve = equity["curve"].as_array().expect("curve");
    assert!(curve.len() >= 2, "{equity}");
    assert_eq!(curve[0]["kind"], "fill", "{equity}");

    // Clone: a new account in the same token's list, empty history.
    let clone = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_clone",
            json!({ "id": id, "goal": false }),
        )
        .await,
    );
    let copy = clone["id"].as_str().expect("clone id").to_owned();
    assert_ne!(copy, id, "{clone}");
    let empty = payload(&mcp_tool(&state, &agent, "lab_stats", json!({ "id": copy })).await);
    assert_eq!(empty["stats"]["count"], 0, "{empty}");

    let finished = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_finish",
            json!({ "id": id, "note": "round over" }),
        )
        .await,
    );
    assert_eq!(finished["status"], "finished", "{finished}");
    assert_eq!(finished["statusReason"], "round over", "{finished}");
    let again = payload(&mcp_tool(&state, &agent, "lab_finish", json!({ "id": id })).await);
    assert_eq!(again["error"]["code"], "already_finished", "{again}");

    // The audit names the agent's id, not just the tool (51.5).
    let id: String = sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'agent-a'")
        .fetch_one(&state.pool)
        .await
        .expect("token id");
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT actor, detail_json FROM audit WHERE action = 'mcp.call' ORDER BY ts, id",
    )
    .fetch_all(&state.pool)
    .await
    .expect("audit rows");
    assert!(
        rows.iter()
            .any(|(actor, detail)| actor == &format!("agent:{id}")
                && detail.contains("\"lab_create\"")),
        "{rows:?}"
    );
}

/// 52.6: the token's quota counts active accounts, and finishing frees a slot.
#[tokio::test]
async fn the_lab_quota_refuses_the_sixth_active_account() {
    let state = state().await;
    pin_trading(&state).await;
    let agent = mint(&state, "quota-agent").await;
    let mut last = String::new();
    for round in 0..5 {
        let created = payload(
            &mcp_tool(
                &state,
                &agent,
                "lab_create",
                json!({ "label": format!("round {round}"), "startingBalance": 5_000.0 }),
            )
            .await,
        );
        last = created["id"].as_str().expect("id").to_owned();
    }
    let refused = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_create",
            json!({ "label": "one too many", "startingBalance": 5_000.0 }),
        )
        .await,
    );
    assert_eq!(refused["error"]["code"], "lab_quota", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains('5'),
        "{refused}"
    );

    // Finishing one active account frees the slot.
    let finished = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_finish",
            json!({ "id": last, "note": "done" }),
        )
        .await,
    );
    assert_eq!(finished["status"], "finished", "{finished}");
    let allowed = payload(
        &mcp_tool(
            &state,
            &agent,
            "lab_create",
            json!({ "label": "the next one", "startingBalance": 5_000.0 }),
        )
        .await,
    );
    assert!(allowed["id"].as_str().is_some(), "{allowed}");
}

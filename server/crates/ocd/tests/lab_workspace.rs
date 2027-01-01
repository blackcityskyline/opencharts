//! 77.2 — the Lab workspace owns its accounts and history; the Terminal does
//! not see Lab fills and the reverse. The Journal reads both sources through
//! the links spine and names the source on every row.

mod support;
use support::{body, call, session_request};

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use ocd::{AppState, ServerEvent};
use serde_json::json;

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    support::session_cookie(&response)
}

fn with_account(mut request: Request<Body>, account: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

fn quote(state: &AppState, symbol: &str, bid: f64, ask: f64) {
    state.announce(ServerEvent::Tick {
        instrument: symbol.to_owned(),
        bid,
        ask,
        ts: 1_000,
    });
}

async fn seed_trade(
    state: &AppState,
    id: &str,
    account: &str,
    symbol: &str,
    source: &str,
    opened_at: i64,
) {
    let user: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO trades (id, account_id, symbol, side, opened_at, status, tick_size, \
         lots_total, entry_avg, source, created_at, updated_at, user_id) \
         VALUES (?, ?, ?, 'buy', ?, 'open', '0.0001', 0.1, 110000, ?, 1, 1, ?)",
    )
    .bind(id)
    .bind(account)
    .bind(symbol)
    .bind(opened_at)
    .bind(source)
    .bind(user)
    .execute(&state.pool)
    .await
    .expect("seed trade");
}

#[tokio::test]
async fn lab_and_terminal_histories_stay_apart_and_the_journal_reads_both_sources() {
    let state = support::trading_state(&["EURUSD", "GBPUSD"]).await;
    let session = login(&state).await;
    quote(&state, "EURUSD", 1.0999, 1.1000);

    let lab_id = support::paper_account(&state, &session).await;
    let created = body(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Broker",
                    "platform": "ctrader",
                    "mode": "demo"
                })),
                &session,
            ),
        )
        .await,
    )
    .await;
    let broker_id = created["id"].as_str().expect("broker id").to_owned();

    // A lab fill through the paper route.
    let placed = call(
        &state,
        with_account(
            session_request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": "lab-ws-1-00000001",
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.1
                })),
                &session,
            ),
            &lab_id,
        ),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK, "{}", support::text(placed).await);

    // A broker fill row in the ledger; the Terminal route reads it and never
    // the lab row.
    seed_trade(&state, "broker-fill", &broker_id, "GBPUSD", "broker", 2_000).await;

    let lab_history = body(
        call(
            &state,
            session_request(
                Method::GET,
                &format!("/api/journal/trades?accounts={lab_id}"),
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    let lab_trades = lab_history["trades"].as_array().expect("lab trades");
    assert_eq!(lab_trades.len(), 1, "{lab_history}");
    assert_eq!(lab_trades[0]["symbol"], "EURUSD");
    assert_eq!(lab_trades[0]["source"], "paper");
    assert!(
        !lab_history.to_string().contains("GBPUSD"),
        "a broker fill leaked into the lab history: {lab_history}"
    );

    let broker_history = body(
        call(
            &state,
            session_request(
                Method::GET,
                &format!("/api/journal/trades?accounts={broker_id}"),
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    let broker_trades = broker_history["trades"].as_array().expect("broker trades");
    assert_eq!(broker_trades.len(), 1, "{broker_history}");
    assert_eq!(broker_trades[0]["symbol"], "GBPUSD");
    assert_eq!(broker_trades[0]["source"], "broker");
    assert!(
        !broker_history.to_string().contains("EURUSD"),
        "a lab fill leaked into the Terminal history: {broker_history}"
    );

    // The default journal stays broker-only for backwards compatibility, and
    // `includePaper=true` joins both while naming each row's source.
    let default_view = body(
        call(
            &state,
            session_request(Method::GET, "/api/journal/trades", None, &session),
        )
        .await,
    )
    .await;
    assert_eq!(
        default_view["trades"].as_array().map(Vec::len),
        Some(1),
        "{default_view}"
    );
    let both = body(
        call(
            &state,
            session_request(
                Method::GET,
                "/api/journal/trades?includePaper=true",
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    let rows = both["trades"].as_array().expect("both rows");
    assert_eq!(rows.len(), 2, "{both}");
    let sources: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["source"].as_str())
        .collect();
    assert!(sources.contains(&"paper") && sources.contains(&"broker"), "{both}");

    // The lab dashboard has its own book: the fill is an open position and the
    // order row is readable there.
    let dashboard = body(
        call(
            &state,
            session_request(
                Method::GET,
                &format!("/api/lab/accounts/{lab_id}"),
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(dashboard["positions"].as_array().map(Vec::len), Some(1), "{dashboard}");
    assert!(
        dashboard["orders"].as_array().is_some_and(|orders| !orders.is_empty()),
        "the lab page must expose its own order flow: {dashboard}"
    );

    // A finished account is read-only: an order is refused.
    let position_id = dashboard["positions"][0]["id"]
        .as_str()
        .expect("position id")
        .to_owned();
    let closed = call(
        &state,
        with_account(
            session_request(
                Method::POST,
                &format!("/api/trading/positions/{position_id}/close"),
                Some(json!({ "idempotencyKey": "lab-ws-close-1" })),
                &session,
            ),
            &lab_id,
        ),
    )
    .await;
    assert_eq!(closed.status(), StatusCode::OK, "{}", support::text(closed).await);
    let finished = body(
        call(
            &state,
            session_request(
                Method::POST,
                &format!("/api/accounts/{lab_id}/finish"),
                Some(json!({})),
                &session,
            ),
        )
        .await,
    )
    .await;
    assert!(finished["error"].is_null(), "{finished}");
    let refused = call(
        &state,
        with_account(
            session_request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": "lab-ws-2-00000002",
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.1
                })),
                &session,
            ),
            &lab_id,
        ),
    )
    .await;
    assert!(
        refused.status().is_client_error(),
        "finished lab account accepted an order: {}",
        refused.status()
    );
}

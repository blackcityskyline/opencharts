//! 74.4 — the trading state response carries the signed-in user's accounts
//! with the broker's balance, and never a secret.

mod support;
use support::{body, call, request};

use axum::http::Method;
use ocd::{db, AppState};
use serde_json::{json, Value};

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
}

#[tokio::test]
async fn trading_state_lists_accounts_with_balance_and_no_secrets() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret").with_trading_idle(60);
    let session = login(&state).await;

    let paper = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Paper EUR",
                    "platform": "paper",
                    "mode": "demo",
                    "startingBalance": 10000.0,
                    "currency": "EUR",
                    "tradingEnabled": true,
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(paper["label"], "Paper EUR");

    let offline = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Offline",
                    "platform": "fake",
                    "mode": "demo",
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(offline["label"], "Offline");

    let state_json = body(
        call(
            &state,
            request(Method::GET, "/api/trading/state", None, Some(&session)),
        )
        .await,
    )
    .await;
    let accounts = state_json["accounts"].as_array().expect("accounts array");
    assert_eq!(accounts.len(), 2);
    let eur = accounts
        .iter()
        .find(|row| row["label"] == "Paper EUR")
        .expect("paper row");
    assert_eq!(eur["platform"], "paper");
    assert_eq!(eur["mode"], "demo");
    assert_eq!(eur["currency"], "EUR");
    assert_eq!(eur["connected"], true);
    assert_eq!(eur["tradingEnabled"], true);
    assert_eq!(eur["balance"], 10000.0);
    assert_eq!(eur["equity"], 10000.0);
    assert_eq!(eur["marginUsed"], 0.0);
    assert_eq!(eur["freeMargin"], 10000.0);

    let unreachable = accounts
        .iter()
        .find(|row| row["label"] == "Offline")
        .expect("offline row");
    assert_eq!(unreachable["connected"], false);
    assert!(unreachable["balance"].is_null());
    assert!(unreachable["equity"].is_null());
    assert!(unreachable["marginUsed"].is_null());
    assert!(unreachable["freeMargin"].is_null());

    let rendered = Value::String(state_json.to_string())
        .to_string()
        .to_lowercase();
    for forbidden in ["secret", "token", "password", "credential"] {
        assert!(
            !rendered.contains(forbidden),
            "state leaked {forbidden}: {state_json}"
        );
    }
}

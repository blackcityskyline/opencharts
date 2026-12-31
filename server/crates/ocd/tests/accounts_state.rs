//! 74.4 — the trading state response carries the signed-in user's accounts
//! with the broker's balance, and never a secret.

mod support;
use support::{body, call, request};

use axum::http::{header, Method};
use ocd::{accounts::AdapterFactory, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use std::sync::Arc;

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

/// 77.1 — a disabled, unlinked or unreachable account has a status and a
/// reason, so the terminal never paints "No open positions" for it.
#[tokio::test]
async fn trading_state_reports_account_status_and_reason() {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([5_u8; 32], pool.clone()));
    let factory: AdapterFactory = Arc::new(|_, _| Err("venue unreachable".to_owned()));
    let state = AppState::new(pool, "secret")
        .with_trading_idle(60)
        .with_secrets(Some(store))
        .with_adapters(Some(factory));
    let session = login(&state).await;

    let disabled = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Disabled",
                    "platform": "ctrader",
                    "mode": "demo",
                    "tradingEnabled": false,
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(disabled["label"], "Disabled");

    let unlinked = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Unlinked",
                    "platform": "ctrader",
                    "mode": "demo",
                    "tradingEnabled": true,
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(unlinked["label"], "Unlinked");

    let unreachable = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Unreachable",
                    "platform": "fake",
                    "mode": "demo",
                    "tradingEnabled": true,
                    "credential": "pw",
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let unreachable_id = unreachable["id"].as_str().expect("id").to_owned();

    // Force the adapter open to fail once, so the desk remembers it.
    let set = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(set.status(), axum::http::StatusCode::OK);
    let unlock = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    let trading = support::trading_cookie(&unlock);
    let mut probe = request(
        Method::GET,
        &format!("/api/trading/accounts/{unreachable_id}/positions"),
        None,
        Some(&session),
    );
    probe.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={trading}").parse().expect("cookie"),
    );
    probe
        .headers_mut()
        .insert("x-ocd-account", unreachable_id.parse().expect("header"));
    let failed = call(&state, probe).await;
    assert!(!failed.status().is_success());

    let state_json = body(
        call(
            &state,
            request(Method::GET, "/api/trading/state", None, Some(&session)),
        )
        .await,
    )
    .await;
    let accounts = state_json["accounts"].as_array().expect("accounts array");
    let disabled_row = accounts
        .iter()
        .find(|row| row["label"] == "Disabled")
        .expect("disabled row");
    assert_eq!(disabled_row["status"], "disabled");
    assert!(disabled_row["statusReason"]
        .as_str()
        .unwrap_or("")
        .contains("Trading is off"));

    let unlinked_row = accounts
        .iter()
        .find(|row| row["label"] == "Unlinked")
        .expect("unlinked row");
    assert_eq!(unlinked_row["status"], "unlinked");
    assert!(!unlinked_row["statusReason"]
        .as_str()
        .unwrap_or("")
        .is_empty());

    let unreachable_row = accounts
        .iter()
        .find(|row| row["label"] == "Unreachable")
        .expect("unreachable row");
    assert_eq!(unreachable_row["status"], "unavailable");
    assert!(unreachable_row["statusReason"]
        .as_str()
        .unwrap_or("")
        .contains("venue unreachable"));
}

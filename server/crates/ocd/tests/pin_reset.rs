//! 74.7 — `ocd reset-pin`: clears the PIN, unlock tokens and failed-PIN
//! counter, revokes money-right agent tokens and audits source cli without
//! opening trading.

mod support;
use std::{fs, path::PathBuf};

use axum::http::{Method, StatusCode};
use ocd::{db, AppState};
use serde_json::{json, Value};
use support::{api_request, body, call, login, request, session_request};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-pin-reset-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

async fn set_pin(state: &AppState, session: &str, pin: &str) -> StatusCode {
    call(
        state,
        session_request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": pin})),
            session,
        ),
    )
    .await
    .status()
}

async fn unlock_response(state: &AppState, session: &str, pin: &str) -> axum::response::Response {
    call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": pin})),
            Some(session),
        ),
    )
    .await
}

async fn unlock(state: &AppState, session: &str, pin: &str) -> (StatusCode, Value) {
    let response = unlock_response(state, session, pin).await;
    let status = response.status();
    (status, body(response).await)
}

async fn trading_cookie(state: &AppState, session: &str) -> String {
    let response = unlock_response(state, session, "123456").await;
    assert_eq!(response.status(), StatusCode::OK);
    support::trading_cookie(&response)
}

async fn mint(
    state: &AppState,
    session: &str,
    trading: &str,
    payload: Value,
) -> (StatusCode, Value) {
    let response = call(
        state,
        api_request(
            Method::POST,
            "/api/api-tokens",
            Some(payload),
            Some(session),
            Some(trading),
            None,
            None,
        ),
    )
    .await;
    let status = response.status();
    (status, body(response).await)
}

async fn state_of(state: &AppState, session: &str) -> Value {
    body(
        call(
            state,
            session_request(Method::GET, "/api/trading/state", None, session),
        )
        .await,
    )
    .await
}

#[tokio::test]
async fn reset_pin_cli_clears_unlock_tokens_and_money_tokens_and_audits() {
    let root = scratch("cli");
    let db_path = root.join("ocd.sqlite");
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).expect("data dir");
    let pools = db::open(&db_path).await.expect("open");
    let state = AppState::new(pools.write.clone(), "secret");

    let session = login(&state).await;
    let owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    let account = body(
        call(
            &state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Unchanged", "platform": "fake", "mode": "demo"})),
                &session,
            ),
        )
        .await,
    )
    .await;
    let account_id = account["id"].as_str().expect("account id").to_owned();
    let patched = call(
        &state,
        session_request(
            Method::PATCH,
            &format!("/api/accounts/{account_id}"),
            Some(json!({"tradingEnabled": true})),
            &session,
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK);

    assert_eq!(set_pin(&state, &session, "123456").await, StatusCode::OK);
    let trading = trading_cookie(&state, &session).await;

    // Mint a non-money token that must stay, and money-right tokens that must
    // be revoked by the reset.
    let (status, read) = mint(&state, &session, &trading, json!({"label": "Reader"})).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let reader = read["token"].as_str().expect("reader token").to_owned();
    let (status, trade) = mint(
        &state,
        &session,
        &trading,
        json!({
            "label": "Money",
            "scopes": ["trade"],
            "maxLots": 0.1,
            "symbols": ["EURUSD"],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{trade}");
    let trade_token = trade["token"].as_str().expect("trade token").to_owned();
    let (status, spend) = mint(
        &state,
        &session,
        &trading,
        json!({"label": "Spend", "scopes": ["spend"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{spend}");
    let spend_token = spend["token"].as_str().expect("spend token").to_owned();
    assert_eq!(
        call(
            &state,
            api_request(
                Method::GET,
                "/api/me",
                None,
                None,
                None,
                Some(&reader),
                None
            )
        )
        .await
        .status(),
        StatusCode::OK
    );

    // Wrong PINs trip the throttle; the reset must clear that state too.
    for _ in 0..5 {
        let (status, wrong) = unlock(&state, &session, "000000").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{wrong}");
    }
    let (locked, locked_body) = unlock(&state, &session, "123456").await;
    assert_eq!(locked, StatusCode::TOO_MANY_REQUESTS, "{locked_body}");

    // A raised kill switch and account modes are not part of the reset.
    sqlx::query(
        "INSERT INTO trading_kill_switches (user_id, kill_switch, updated_at) VALUES (?, 1, 0) \
         ON CONFLICT(user_id) DO UPDATE SET kill_switch = 1",
    )
    .bind(owner)
    .execute(&state.pool)
    .await
    .expect("kill switch");
    let accounts_before: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT id, mode, trading_enabled, COALESCE(secret_id, '') IS NOT NULL FROM accounts \
         WHERE id = ?",
    )
    .bind(&account_id)
    .fetch_all(&state.pool)
    .await
    .expect("accounts before");
    let before = state_of(&state, &session).await;
    assert_eq!(before["killSwitch"], true);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd"))
        .arg("reset-pin")
        .env("OCD_DB", &db_path)
        .env("OCD_DATA_DIR", &data_dir)
        .env("OCD_PASSWORD", "")
        .output()
        .expect("run ocd reset-pin");
    assert!(
        output.status.success(),
        "reset-pin failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let pins: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trading_pins WHERE user_id = ?")
        .bind(owner)
        .fetch_one(&state.pool)
        .await
        .expect("pins");
    assert_eq!(pins, 0);
    let unlocks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM unlock_tokens WHERE user_id = ?")
        .bind(owner)
        .fetch_one(&state.pool)
        .await
        .expect("unlock tokens");
    assert_eq!(unlocks, 0);
    let failures: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM meta WHERE key LIKE 'pin_failures:%'")
            .fetch_one(&state.pool)
            .await
            .expect("failure rows");
    assert_eq!(failures, 0);

    let tokens: Vec<(String, String)> =
        sqlx::query_as("SELECT label, scopes FROM api_tokens WHERE user_id = ? ORDER BY label")
            .bind(owner)
            .fetch_all(&state.pool)
            .await
            .expect("tokens");
    assert_eq!(tokens.len(), 1, "{tokens:?}");
    assert_eq!(tokens[0].0, "Reader");
    assert!(tokens[0].1.contains("read"));
    assert_eq!(
        call(
            &state,
            api_request(
                Method::GET,
                "/api/me",
                None,
                None,
                None,
                Some(&reader),
                None
            )
        )
        .await
        .status(),
        StatusCode::OK
    );
    for gone in [&trade_token, &spend_token] {
        let response = call(
            &state,
            api_request(Method::GET, "/api/me", None, None, None, Some(gone), None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(response).await["error"]["code"], "invalid_token");
    }

    let after = state_of(&state, &session).await;
    assert_eq!(after["pinSet"], false);
    assert_eq!(after["unlocked"], false);
    assert_eq!(after["killSwitch"], true);
    let accounts_after: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT id, mode, trading_enabled, COALESCE(secret_id, '') IS NOT NULL FROM accounts \
         WHERE id = ?",
    )
    .bind(&account_id)
    .fetch_all(&state.pool)
    .await
    .expect("accounts after");
    assert_eq!(accounts_after, accounts_before);

    let audit: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT actor, action, detail_json, result FROM audit WHERE user_id = ? AND action = 'trading.pin_reset'",
    )
    .bind(owner)
    .fetch_all(&state.pool)
    .await
    .expect("audit");
    assert_eq!(audit.len(), 1, "{audit:?}");
    assert_eq!(audit[0].0, "cli");
    assert_eq!(audit[0].1, "trading.pin_reset");
    let detail: Value = serde_json::from_str(&audit[0].2).expect("detail json");
    assert_eq!(detail["source"], "cli");
    assert_eq!(audit[0].3, "ok");

    // Unlock now reports no PIN; a fresh PIN works and unlocks; a new money
    // token can be issued only after that.
    let (status, missing) = unlock(&state, &session, "123456").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
    assert!(
        missing["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("no PIN")),
        "{missing}"
    );
    assert_eq!(set_pin(&state, &session, "654321").await, StatusCode::OK);
    let (status, unlocked) = unlock(&state, &session, "654321").await;
    assert_eq!(status, StatusCode::OK, "{unlocked}");
    let fresh_response = unlock_response(&state, &session, "654321").await;
    assert_eq!(fresh_response.status(), StatusCode::OK);
    let fresh = support::trading_cookie(&fresh_response);
    let (status, created) = mint(
        &state,
        &session,
        &fresh,
        json!({
            "label": "Fresh money",
            "scopes": ["trade"],
            "maxLots": 0.1,
            "symbols": ["EURUSD"],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
}

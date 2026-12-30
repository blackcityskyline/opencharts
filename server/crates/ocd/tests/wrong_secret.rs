//! 73.21b — a wrong PIN or password is a refusal, not a lost session.

mod support;
use support::{body, call, request};

use axum::http::{Method, StatusCode};
use ocd::{db, AppState};
use serde_json::json;

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    support::session_cookie(&response)
}

async fn me(state: &AppState, session: &str) -> StatusCode {
    call(state, request(Method::GET, "/api/me", None, Some(session)))
        .await
        .status()
}

#[tokio::test]
async fn wrong_pin_and_wrong_current_password_are_403_and_keep_the_session() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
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
    assert_eq!(set.status(), StatusCode::OK);

    let wrong_unlock = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "000000"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(wrong_unlock.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(wrong_unlock).await["error"]["code"], "wrong_pin");
    assert_eq!(me(&state, &session).await, StatusCode::OK);

    let wrong_change = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "777777", "currentPin": "000000"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(wrong_change.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(wrong_change).await["error"]["code"], "wrong_pin");
    assert_eq!(me(&state, &session).await, StatusCode::OK);

    let wrong_password = call(
        &state,
        request(
            Method::POST,
            "/api/account/password",
            Some(json!({"currentPassword": "wrong", "newPassword": "newsecret"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(wrong_password.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body(wrong_password).await["error"]["code"],
        "wrong_password"
    );
    assert_eq!(me(&state, &session).await, StatusCode::OK);
}

//! 69.9 — the account screen: who I am, my password, my sessions, my export.
//!
//! A session is a row in `sessions`; the account lists its own and revoking one
//! ends it at once: the next request with that cookie is a 401.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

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
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body_of(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json body")
}

async fn login(state: &AppState, name: &str, password: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": name, "password": password })),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "login as {name}");
    cookie(&response)
}

fn cookie(response: &Response) -> String {
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

async fn state() -> AppState {
    AppState::new(db::open_memory().await.expect("db"), "secret")
}

/// The account names the user and every live session of his, one of them
/// this one; the token itself is never echoed.
#[tokio::test]
async fn the_account_lists_its_own_sessions() {
    let state = state().await;
    let first = login(&state, "owner", "secret").await;
    let second = login(&state, "owner", "secret").await;

    let response = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&first)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_of(response).await;
    assert_eq!(body["name"], "owner");
    let sessions = body["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 2, "{body}");
    assert_eq!(
        sessions
            .iter()
            .filter(|entry| entry["current"] == true)
            .count(),
        1,
        "exactly one session is this one: {body}"
    );
    for entry in sessions {
        let id = entry["id"].as_str().expect("id");
        assert!(!id.is_empty());
        assert!(!id.eq(&first) && !id.eq(&second), "the token was echoed");
    }

    // The second user sees only his own session, never the owner's rows.
    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let other = login(&state, "second", "pw2").await;
    let body = body_of(
        call(
            &state,
            request(Method::GET, "/api/account", None, Some(&other)),
        )
        .await,
    )
    .await;
    assert_eq!(body["name"], "second");
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1, "{body}");
}

/// Revoking another session ends it at once; the caller's own keeps working.
#[tokio::test]
async fn revoking_a_session_ends_it_at_once() {
    let state = state().await;
    let mine = login(&state, "owner", "secret").await;
    let other = login(&state, "owner", "secret").await;

    let body = body_of(
        call(
            &state,
            request(Method::GET, "/api/account", None, Some(&mine)),
        )
        .await,
    )
    .await;
    let sessions = body["sessions"].as_array().expect("sessions");
    let victim = sessions
        .iter()
        .find(|entry| entry["current"] != true)
        .and_then(|entry| entry["id"].as_str())
        .expect("the other session")
        .to_owned();

    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/sessions/{victim}"),
            None,
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    // The revoked cookie is dead on the next request, not at its expiry.
    let dead = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&other)),
    )
    .await;
    assert_eq!(dead.status(), StatusCode::UNAUTHORIZED);

    // Mine still works, and the list shrank to one.
    let body = body_of(
        call(
            &state,
            request(Method::GET, "/api/account", None, Some(&mine)),
        )
        .await,
    )
    .await;
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1, "{body}");

    // An unknown id is a 404, never another user's row.
    let response = call(
        &state,
        request(Method::DELETE, "/api/sessions/deadbeef", None, Some(&mine)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Another user's real session is invisible: a 404, and it still works.
    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let theirs = login(&state, "second", "pw2").await;
    let body = body_of(
        call(
            &state,
            request(Method::GET, "/api/account", None, Some(&theirs)),
        )
        .await,
    )
    .await;
    let foreign = body["sessions"][0]["id"].as_str().expect("id").to_owned();
    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/sessions/{foreign}"),
            None,
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let alive = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&theirs)),
    )
    .await;
    assert_eq!(
        alive.status(),
        StatusCode::OK,
        "another user's revoke worked"
    );
}

/// Revoking the session that asks also clears its cookie.
#[tokio::test]
async fn revoking_this_session_logs_out() {
    let state = state().await;
    let mine = login(&state, "owner", "secret").await;
    let body = body_of(
        call(
            &state,
            request(Method::GET, "/api/account", None, Some(&mine)),
        )
        .await,
    )
    .await;
    let id = body["sessions"][0]["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/sessions/{id}"),
            None,
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let cleared = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.starts_with("ocd_session=;"));
    assert!(cleared, "the cookie was left in the browser");

    // The row is gone: replaying the same cookie is a 401.
    let replay = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&mine)),
    )
    .await;
    assert_eq!(
        replay.status(),
        StatusCode::UNAUTHORIZED,
        "the session row survived"
    );
}

/// A password change needs the current password, and ends every other session.
#[tokio::test]
async fn a_password_change_needs_the_old_one_and_ends_other_sessions() {
    let state = state().await;
    let mine = login(&state, "owner", "secret").await;
    let other = login(&state, "owner", "secret").await;

    let wrong = call(
        &state,
        request(
            Method::POST,
            "/api/account/password",
            Some(json!({ "currentPassword": "wrong", "newPassword": "newsecret" })),
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let short = call(
        &state,
        request(
            Method::POST,
            "/api/account/password",
            Some(json!({ "currentPassword": "secret", "newPassword": "short" })),
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(short.status(), StatusCode::BAD_REQUEST);

    let changed = call(
        &state,
        request(
            Method::POST,
            "/api/account/password",
            Some(json!({ "currentPassword": "secret", "newPassword": "newsecret" })),
            Some(&mine),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);

    let dead = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&other)),
    )
    .await;
    assert_eq!(
        dead.status(),
        StatusCode::UNAUTHORIZED,
        "the old session survived"
    );

    // This session survives: only the others were signed out.
    let still = call(
        &state,
        request(Method::GET, "/api/account", None, Some(&mine)),
    )
    .await;
    assert_eq!(
        still.status(),
        StatusCode::OK,
        "the caller was signed out too"
    );

    let again = call(
        &state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": "owner", "password": "newsecret" })),
            None,
        ),
    )
    .await;
    assert_eq!(
        again.status(),
        StatusCode::OK,
        "the new password does not log in"
    );
    let old = call(
        &state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": "owner", "password": "secret" })),
            None,
        ),
    )
    .await;
    assert_eq!(
        old.status(),
        StatusCode::UNAUTHORIZED,
        "the old password still works"
    );
}

/// The journal page's CSV download is a journal, not the account's export.
#[tokio::test]
async fn a_journal_download_does_not_carry_settings_unless_asked() {
    let state = state().await;
    let token = login(&state, "owner", "secret").await;
    call(
        &state,
        request(
            Method::PUT,
            "/api/settings/layouts",
            Some(json!({ "doc": { "active": "desk" }, "baseRev": null })),
            Some(&token),
        ),
    )
    .await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(json!({ "format": "csv", "filters": {} })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("zip");
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("journal.csv"), "no journal in the zip");
    assert!(
        !text.contains("settings/"),
        "a journal download carried settings"
    );
}

/// The export is the account's data: the settings documents ride in the zip,
/// and no password or PIN hash does.
#[tokio::test]
async fn the_export_carries_the_settings_and_never_a_hash() {
    let state = state().await;
    let token = login(&state, "owner", "secret").await;
    let put = call(
        &state,
        request(
            Method::PUT,
            "/api/settings/layouts",
            Some(json!({ "doc": { "active": "desk" }, "baseRev": null })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(put.status(), StatusCode::OK);
    sqlx::query("UPDATE users SET password_hash = 'PASSWORD-HASH-MARKER' WHERE name = 'owner'")
        .execute(&state.pool)
        .await
        .unwrap();
    let owner: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&state.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO trading_pins (user_id, pin_hash, updated_at) \
         VALUES (?, 'PIN-HASH-MARKER', 1) ON CONFLICT (user_id) DO UPDATE SET \
         pin_hash = excluded.pin_hash",
    )
    .bind(owner)
    .execute(&state.pool)
    .await
    .unwrap();

    // A second user's document must never ride in this zip.
    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let other = login(&state, "second", "pw2").await;
    let put = call(
        &state,
        request(
            Method::PUT,
            "/api/settings/layouts",
            Some(json!({ "doc": { "active": "SECOND-USER-MARKER" }, "baseRev": null })),
            Some(&other),
        ),
    )
    .await;
    assert_eq!(put.status(), StatusCode::OK);

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(json!({ "format": "obsidian", "filters": {}, "includeSettings": true })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("zip");
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("settings/layouts.json"),
        "no settings document in the zip"
    );
    assert!(
        text.contains("{\"active\":\"desk\"}"),
        "the settings document is not in the zip"
    );
    assert!(
        !text.contains("PASSWORD-HASH-MARKER"),
        "the password hash leaked"
    );
    assert!(!text.contains("PIN-HASH-MARKER"), "the PIN hash leaked");
    assert!(!text.contains("$argon2"), "an argon2 hash leaked");
    assert!(
        !text.contains("SECOND-USER-MARKER"),
        "another user's settings document leaked"
    );
}

mod support;
use std::net::SocketAddr;
use support::call;

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Algorithm, Argon2, Params, Version,
};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{db, AppState};
use serde_json::{json, Value};

fn request(method: Method, uri: &str, body: Option<Value>, cookie: Option<&str>) -> Request<Body> {
    request_as("127.0.0.1", method, uri, body, cookie, None)
}

/// The same request from a chosen TCP peer, optionally carrying `X-Real-IP`.
fn request_as(
    peer: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
    real_ip: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = cookie {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    if let Some(real_ip) = real_ip {
        builder = builder.header("x-real-ip", real_ip);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request.extensions_mut().insert(ConnectInfo(
        format!("{peer}:40000")
            .parse::<SocketAddr>()
            .expect("peer address"),
    ));
    request
}

async fn login(state: &AppState, password: &str) -> Response {
    login_from(state, password, None).await
}

async fn login_from(state: &AppState, password: &str, real_ip: Option<&str>) -> Response {
    let mut builder = Request::builder().method(Method::POST).uri("/api/login");
    builder = builder.header(header::CONTENT_TYPE, "application/json");
    if let Some(real_ip) = real_ip {
        builder = builder.header("x-real-ip", real_ip);
    }
    let mut request = builder
        .body(Body::from(json!({ "password": password }).to_string()))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    call(state, request).await
}

fn session_token(response: &Response) -> String {
    let value = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii");
    assert!(value.contains("HttpOnly"));
    assert!(value.contains("Secure"));
    assert!(value.contains("SameSite=Lax"));
    assert!(value.contains("Max-Age=2592000"));
    value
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

/// A real user row with a deliberately cheap Argon2id hash, so lockout tests
/// exercise the login throttle without spending seconds in the KDF.
async fn fast_state() -> AppState {
    let state = state().await;
    ocd::users::ensure_owner(&state.pool, &ocd::sources::owner())
        .await
        .expect("owner row");
    let salt = SaltString::generate(&mut OsRng);
    let params = Params::new(8, 1, 1, None).expect("argon2 params");
    let hash = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(b"secret", &salt)
        .expect("hash")
        .to_string();
    sqlx::query("UPDATE users SET password_hash = ? WHERE name = ?")
        .bind(hash)
        .bind(ocd::sources::owner())
        .execute(&state.pool)
        .await
        .expect("owner hash");
    state
}

#[tokio::test]
async fn wrong_password_is_401_without_a_cookie() {
    let state = state().await;
    let response = login(&state, "wrong").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn five_failures_lock_the_ip_out() {
    let state = fast_state().await.with_clock(1_000);
    for _ in 0..5 {
        assert_eq!(
            login(&state, "wrong").await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let response = login(&state, "secret").await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_trusted_proxy_locks_only_the_forwarded_client() {
    let state = fast_state()
        .await
        .with_trusted_proxies("127.0.0.0/8")
        .with_clock(1_000);
    for _ in 0..5 {
        assert_eq!(
            login_from(&state, "wrong", Some("203.0.113.9"))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    assert_eq!(
        login_from(&state, "wrong", Some("203.0.113.10"))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login_from(&state, "secret", Some("203.0.113.10"))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        login_from(&state, "secret", Some("203.0.113.9"))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_lockout_window_uses_the_state_clock() {
    let state = fast_state()
        .await
        .with_trusted_proxies("127.0.0.0/8")
        .with_clock(1_000);
    for _ in 0..5 {
        assert_eq!(
            login_from(&state, "wrong", Some("203.0.113.9"))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    state.set_clock(1_059);
    assert_eq!(
        login_from(&state, "secret", Some("203.0.113.9"))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    state.set_clock(1_060);
    let response = login_from(&state, "secret", Some("203.0.113.9")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let token = session_token(&response);
    let me = call(&state, request(Method::GET, "/api/me", None, Some(&token))).await;
    assert_eq!(me.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_untrusted_peer_cannot_spoof_the_header() {
    let state = fast_state()
        .await
        .with_trusted_proxies("198.51.100.0/24")
        .with_clock(1_000);
    for attempt in 0..6 {
        assert_eq!(
            login_from(&state, "wrong", Some(&format!("203.0.113.{attempt}")))
                .await
                .status(),
            if attempt < 5 {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::TOO_MANY_REQUESTS
            }
        );
    }
}

#[tokio::test]
async fn login_sets_a_session_cookie_and_guards_me() {
    let state = state().await;
    let response = login(&state, "secret").await;
    assert_eq!(response.status(), StatusCode::OK);
    let token = session_token(&response);
    assert_eq!(token.len(), 64);

    let denied = call(&state, request(Method::GET, "/api/me", None, None)).await;
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let allowed = call(&state, request(Method::GET, "/api/me", None, Some(&token))).await;
    assert_eq!(allowed.status(), StatusCode::OK);
}

async fn login_named(state: &AppState, name: &str, password: &str) -> Response {
    call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": name, "password": password })),
            None,
        ),
    )
    .await
}

#[tokio::test]
async fn a_login_binds_the_session_to_its_user() {
    let state = state().await;
    let owner = ocd::sources::owner();
    let response = login_named(&state, &owner, "secret").await;
    assert_eq!(response.status(), StatusCode::OK);
    let token = session_token(&response);

    let (user_id,): (i64,) = sqlx::query_as("SELECT user_id FROM sessions WHERE token = ?")
        .bind(&token)
        .fetch_one(&state.pool)
        .await
        .expect("session row");
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(&owner)
        .fetch_one(&state.pool)
        .await
        .expect("owner row");
    assert_eq!(user_id, owner_id);

    let me = call(&state, request(Method::GET, "/api/me", None, Some(&token))).await;
    assert_eq!(me.status(), StatusCode::OK);
    assert_eq!(json_body(me).await["user_id"], json!(owner_id));
}

#[tokio::test]
async fn login_reports_the_users_id() {
    let state = state().await;
    let response = login(&state, "secret").await;
    assert_eq!(response.status(), StatusCode::OK);
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = ?")
        .bind(ocd::sources::owner())
        .fetch_one(&state.pool)
        .await
        .expect("owner row");
    let body = json_body(response).await;
    assert_eq!(body["user_id"], json!(owner_id));
}

#[tokio::test]
async fn a_bound_hash_replaces_the_configured_password() {
    let state = state().await;
    // The stored hash, once bound, is the only password that proves the
    // owner: the configured one stops working even though it still matches
    // the process config.
    ocd::users::bind_owner_password(&state.pool, &ocd::sources::owner(), "other-pass")
        .await
        .expect("bind");
    assert_eq!(
        login(&state, "secret").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(login(&state, "other-pass").await.status(), StatusCode::OK);
}

#[tokio::test]
async fn an_unknown_user_is_refused_like_a_wrong_password() {
    let state = state().await;
    let response = login_named(&state, "ghost", "secret").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let body = json_body(response).await;
    assert_eq!(body["error"]["code"], "unauthorized");
}

#[tokio::test]
async fn logout_ends_the_session() {
    let state = state().await;
    let token = session_token(&login(&state, "secret").await);
    let out = call(
        &state,
        request(Method::POST, "/api/logout", None, Some(&token)),
    )
    .await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);
    let after = call(&state, request(Method::GET, "/api/me", None, Some(&token))).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
}

async fn json_body(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn an_open_network_client_needs_no_cookie() {
    let state = state().await.with_open_nets("198.51.100.0/24");

    let inside = call(
        &state,
        request_as("198.51.100.10", Method::GET, "/api/kv", None, None, None),
    )
    .await;
    assert_eq!(inside.status(), StatusCode::OK);

    // Outside the networks the login gate is unchanged (23.1).
    let outside = call(
        &state,
        request_as("203.0.113.7", Method::GET, "/api/me", None, None, None),
    )
    .await;
    assert_eq!(outside.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn me_says_who_authenticated_and_from_where() {
    let state = state().await.with_open_nets("198.51.100.0/24");

    let response = call(
        &state,
        request_as("198.51.100.10", Method::GET, "/api/me", None, None, None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json_body(response).await;
    assert_eq!(body["auth"], "network");
    assert_eq!(body["ip"], "198.51.100.10");

    let token = session_token(&login(&state, "secret").await);
    let response = call(
        &state,
        request_as(
            "203.0.113.7",
            Method::GET,
            "/api/me",
            None,
            Some(&token),
            None,
        ),
    )
    .await;
    let body = json_body(response).await;
    assert_eq!(body["auth"], "session");
}

#[tokio::test]
async fn only_a_trusted_proxy_can_claim_an_open_network_address() {
    let state = state().await.with_open_nets("198.51.100.0/24");

    // nginx on the box: the peer is loopback, the header carries the client.
    let behind_proxy = call(
        &state,
        request_as(
            "127.0.0.1",
            Method::GET,
            "/api/me",
            None,
            None,
            Some("198.51.100.42"),
        ),
    )
    .await;
    assert_eq!(behind_proxy.status(), StatusCode::OK);
    assert_eq!(json_body(behind_proxy).await["ip"], "198.51.100.42");

    // An internet peer cannot spoof its way in with the same header.
    let spoofed = call(
        &state,
        request_as(
            "203.0.113.7",
            Method::GET,
            "/api/kv",
            None,
            None,
            Some("198.51.100.42"),
        ),
    )
    .await;
    assert_eq!(spoofed.status(), StatusCode::UNAUTHORIZED);
}

fn with_headers(mut request: Request<Body>, headers: &[(&str, &str)]) -> Request<Body> {
    for (name, value) in headers {
        request.headers_mut().insert(
            header::HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            value.parse().expect("header value"),
        );
    }
    request
}

#[tokio::test]
async fn a_forged_origin_cannot_write() {
    let state = state().await;
    let token = session_token(&login(&state, "secret").await);

    let forged = with_headers(
        request(
            Method::PUT,
            "/api/kv/oc_test",
            Some(json!({ "value": "x" })),
            Some(&token),
        ),
        &[
            ("host", "198.51.100.10:3001"),
            ("origin", "https://evil.example"),
        ],
    );
    let response = call(&state, forged).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["error"]["code"], "cross_origin");

    let same_origin = with_headers(
        request(
            Method::PUT,
            "/api/kv/oc_test",
            Some(json!({ "value": "x" })),
            Some(&token),
        ),
        &[
            ("host", "198.51.100.10:3001"),
            ("origin", "http://198.51.100.10:3001"),
        ],
    );
    assert_eq!(
        call(&state, same_origin).await.status(),
        StatusCode::OK,
        "same-origin writes pass"
    );

    // PATCH is state-changing too: a forged origin never reaches the handler.
    let forged_patch = with_headers(
        request(
            Method::PATCH,
            "/api/proxies/does-not-exist",
            Some(json!({ "name": "x" })),
            Some(&token),
        ),
        &[
            ("host", "198.51.100.10:3001"),
            ("origin", "https://evil.example"),
        ],
    );
    let response = call(&state, forged_patch).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["error"]["code"], "cross_origin");

    let no_origin = request(
        Method::PUT,
        "/api/kv/oc_test",
        Some(json!({ "value": "y" })),
        Some(&token),
    );
    assert_eq!(
        call(&state, no_origin).await.status(),
        StatusCode::OK,
        "curl and smoke send no Origin"
    );
}

#[tokio::test]
async fn cross_site_fetch_metadata_is_refused() {
    let state = state().await;
    let token = session_token(&login(&state, "secret").await);
    let cross_site = with_headers(
        request(
            Method::POST,
            "/api/kv",
            Some(json!({ "value": "x" })),
            Some(&token),
        ),
        &[("sec-fetch-site", "cross-site")],
    );
    let response = call(&state, cross_site).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_body(response).await["error"]["code"], "cross_origin");
}

#[tokio::test]
async fn an_open_network_client_with_a_valid_cookie_is_a_session_and_can_set_the_pin() {
    let state = state().await.with_open_nets("198.51.100.0/24");
    let token = session_token(&login(&state, "secret").await);

    let response = call(
        &state,
        request_as(
            "198.51.100.10",
            Method::GET,
            "/api/me",
            None,
            Some(&token),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["auth"], "session");

    let pin = call(
        &state,
        request_as(
            "198.51.100.10",
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&token),
            None,
        ),
    )
    .await;
    assert_eq!(
        pin.status(),
        StatusCode::OK,
        "a session from an open network sets the PIN"
    );
}

#[tokio::test]
async fn an_open_network_cookie_that_is_missing_stale_or_unknown_is_still_network() {
    let state = state().await.with_open_nets("198.51.100.0/24");

    for cookie in [None, Some("not-a-session")] {
        let response = call(
            &state,
            request_as("198.51.100.10", Method::GET, "/api/me", None, cookie, None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(json_body(response).await["auth"], "network");
    }

    let expired = session_token(&login(&state, "secret").await);
    sqlx::query("UPDATE sessions SET expires_at = 0 WHERE token = ?")
        .bind(&expired)
        .execute(&state.pool)
        .await
        .expect("expire session");
    let response = call(
        &state,
        request_as(
            "198.51.100.10",
            Method::GET,
            "/api/me",
            None,
            Some(&expired),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["auth"], "network");
}

#[tokio::test]
async fn an_open_network_without_a_session_still_cannot_set_the_pin() {
    let state = state().await.with_open_nets("198.51.100.0/24");
    let response = call(
        &state,
        request_as(
            "198.51.100.10",
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        json_body(response).await["error"]["code"],
        "session_required"
    );
}

#[tokio::test]
async fn an_open_network_with_a_bearer_token_stays_a_token() {
    use sha2::{Digest, Sha256};
    let state = state().await.with_open_nets("198.51.100.0/24");
    let token = "ocd_auth_token_test";
    let hash: String = Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at) \
         VALUES ('t1', 'agent', 'ocd_', ?, '[\"read\"]', 1)",
    )
    .bind(&hash)
    .execute(&state.pool)
    .await
    .expect("token row");
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/me")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("request");
    let mut request = request;
    request.extensions_mut().insert(ConnectInfo(
        "198.51.100.10:40000".parse::<SocketAddr>().expect("peer"),
    ));
    let response = call(&state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await["auth"], "token");
}

#[tokio::test]
async fn outside_an_open_network_a_stale_or_unknown_cookie_is_401() {
    let state = state().await;
    let expired = session_token(&login(&state, "secret").await);
    sqlx::query("UPDATE sessions SET expires_at = 0 WHERE token = ?")
        .bind(&expired)
        .execute(&state.pool)
        .await
        .expect("expire session");
    for cookie in [Some(expired.as_str()), Some("not-a-session")] {
        let response = call(
            &state,
            request_as("203.0.113.7", Method::GET, "/api/me", None, cookie, None),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

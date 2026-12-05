use std::net::SocketAddr;

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Option<Value>, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = cookie {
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
    assert!(value.contains("SameSite=Strict"));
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

#[tokio::test]
async fn wrong_password_is_401_without_a_cookie() {
    let state = state().await;
    let response = login(&state, "wrong").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn five_failures_lock_the_ip_out() {
    let state = state().await;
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
    let state = state().await.with_trusted_proxies("127.0.0.0/8");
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
async fn an_untrusted_peer_cannot_spoof_the_header() {
    let state = state().await.with_trusted_proxies("10.0.0.0/8");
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

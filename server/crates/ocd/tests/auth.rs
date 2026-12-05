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
    call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": password })),
            None,
        ),
    )
    .await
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

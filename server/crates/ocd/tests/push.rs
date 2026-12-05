//! Web Push: the subscribe/key endpoints, one encrypted delivery against a mock
//! push service, and the row a `410 Gone` deletes.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{ConnectInfo, State},
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use ocd::{
    app, db,
    notifier::{Notification, Notifier},
    webpush::WebPush,
    AppState,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;

/// The throwaway VAPID pair in `server/fixtures`; the public half is also the
/// subscription `p256dh` in these tests.
const PUBLIC_KEY: &str =
    "BJSVe0fh4wRwFvrbKfhfm8bdOvb5ylRaiIxmzEHlprOteCQVCvopbr7p5NOxmqha-8ZACt-x6QZQIxGR-4-A8KE";
const AUTH: &str = "-Q2n1HLawF_CBJnN33Q5LQ";

fn private_key() -> String {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/vapid-test-private.pem"
    );
    std::fs::read_to_string(path).expect("vapid test key")
}

type Seen = Arc<Mutex<Vec<(HeaderMap, Vec<u8>)>>>;

#[derive(Clone, Default)]
struct Mock {
    status: Arc<Mutex<Option<StatusCode>>>,
    seen: Seen,
}

async fn push(State(mock): State<Mock>, headers: HeaderMap, body: Bytes) -> Response {
    mock.seen
        .lock()
        .await
        .push((headers.clone(), body.to_vec()));
    let status = mock.status.lock().await.unwrap_or(StatusCode::CREATED);
    status.into_response()
}

async fn mock_push(status: Option<StatusCode>) -> (SocketAddr, Mock) {
    let mock = Mock::default();
    *mock.status.lock().await = status;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let served = mock.clone();
    tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(push).with_state(served))
            .await
            .expect("serve");
    });
    (addr, mock)
}

fn push_notifier(pool: SqlitePool) -> WebPush {
    WebPush::from_lookup(pool, |key| match key {
        "VAPID_PRIVATE_KEY" => Some(private_key()),
        "VAPID_PUBLIC_KEY" => Some(PUBLIC_KEY.to_owned()),
        "VAPID_SUBJECT" => Some("mailto:test@example.com".to_owned()),
        _ => None,
    })
    .expect("configured")
    .with_retry_delay(std::time::Duration::from_millis(1))
}

fn state_with_channel(pool: SqlitePool, push: WebPush) -> AppState {
    AppState::new(pool, "secret").with_notifiers(vec![Arc::new(push) as Arc<dyn Notifier>])
}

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

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            None,
        ),
    )
    .await;
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("pair")
        .strip_prefix("ocd_session=")
        .expect("cookie")
        .to_owned()
}

fn subscription(endpoint: &str) -> Value {
    json!({
        "endpoint": endpoint,
        "keys": { "p256dh": PUBLIC_KEY, "auth": AUTH },
    })
}

async fn store(pool: &SqlitePool, endpoint: &str) {
    sqlx::query(
        "INSERT INTO push_subscriptions (endpoint, p256dh, auth, created_at) VALUES (?, ?, ?, 0)",
    )
    .bind(endpoint)
    .bind(PUBLIC_KEY)
    .bind(AUTH)
    .execute(pool)
    .await
    .expect("subscription row");
}

#[tokio::test]
async fn a_subscription_is_stored_once_and_needs_a_session() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");

    let unauthorized = call(
        &state,
        request(
            Method::POST,
            "/api/push/subscribe",
            Some(subscription("https://push.example/1")),
            None,
        ),
    )
    .await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let token = login(&state).await;
    for _ in 0..2 {
        let response = call(
            &state,
            request(
                Method::POST,
                "/api/push/subscribe",
                Some(subscription("https://push.example/1")),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn an_insecure_endpoint_is_rejected() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/push/subscribe",
            Some(subscription("http://push.example/1")),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_key_endpoint_reports_the_configured_public_key() {
    let pool = db::open_memory().await.expect("db");
    let state = state_with_channel(pool.clone(), push_notifier(pool.clone()));
    let token = login(&state).await;

    let response = call(
        &state,
        request(Method::GET, "/api/push/key", None, Some(&token)),
    )
    .await;
    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(body["publicKey"], PUBLIC_KEY);

    let bare = AppState::new(pool, "secret");
    let token = login(&bare).await;
    let response = call(
        &bare,
        request(Method::GET, "/api/push/key", None, Some(&token)),
    )
    .await;
    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let body: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(body["publicKey"], Value::Null);
}

#[tokio::test]
async fn an_alert_is_encrypted_and_signed_for_the_push_service() {
    let (addr, mock) = mock_push(None).await;
    let pool = db::open_memory().await.expect("db");
    store(&pool, &format!("http://{addr}/push")).await;

    let push = push_notifier(pool);
    let notification = Notification {
        symbol: "EURUSD".to_owned(),
        kind: "horizontal".to_owned(),
        price: 1.2,
        ts: 1_001,
        message: "EURUSD crossed horizontal at 1.2".to_owned(),
        up: true,
        decimals: 5,
    };
    push.send(&notification).await.expect("delivered");

    let seen = mock.seen.lock().await;
    let (headers, body) = seen.first().expect("one request");
    assert_eq!(headers[header::CONTENT_ENCODING], "aes128gcm");
    assert!(headers.contains_key("ttl"));
    let authorization = headers[header::AUTHORIZATION]
        .to_str()
        .expect("ascii")
        .to_owned();
    assert!(
        authorization.starts_with("vapid t=") && authorization.contains(", k="),
        "unexpected Authorization: {authorization}"
    );
    assert!(!body.is_empty(), "encrypted payload is present");
}

#[tokio::test]
async fn a_gone_endpoint_is_deleted() {
    let (addr, _mock) = mock_push(Some(StatusCode::GONE)).await;
    let pool = db::open_memory().await.expect("db");
    store(&pool, &format!("http://{addr}/push")).await;

    let push = push_notifier(pool.clone());
    let notification = Notification {
        symbol: "EURUSD".to_owned(),
        kind: "horizontal".to_owned(),
        price: 1.2,
        ts: 1_001,
        message: "EURUSD crossed horizontal at 1.2".to_owned(),
        up: true,
        decimals: 5,
    };
    push.send(&notification)
        .await
        .expect("gone is not an error");

    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_subscriptions")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows, 0);
}

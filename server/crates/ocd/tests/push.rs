//! Web Push: the subscribe/key endpoints, one encrypted delivery against a mock
//! push service, and the row a `410 Gone` deletes.

mod support;
use std::{net::SocketAddr, sync::Arc};
use support::{call, request};

use axum::{
    body::{to_bytes, Bytes},
    extract::State,
    http::{header, HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    Router,
};
use ocd::{
    db,
    notifier::{Notification, Notifier},
    webpush::WebPush,
    AppState,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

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
    paths: Arc<Mutex<Vec<String>>>,
}

async fn push(State(mock): State<Mock>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    mock.paths.lock().await.push(uri.path().to_owned());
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

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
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

async fn store_for(pool: &SqlitePool, endpoint: &str, user_id: i64) {
    sqlx::query(
        "INSERT INTO push_subscriptions (endpoint, p256dh, auth, created_at, user_id) \
         VALUES (?, ?, ?, 0, ?)",
    )
    .bind(endpoint)
    .bind(PUBLIC_KEY)
    .bind(AUTH)
    .bind(user_id)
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

#[tokio::test]
async fn script_push_routes_by_user_and_does_not_share_its_rate_window() {
    let (addr, mock) = mock_push(None).await;
    let (state, _owner, _second) = support::two_user_state().await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&state.pool)
        .await
        .expect("owner id");
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second id");
    store_for(&state.pool, &format!("http://{addr}/owner"), owner_id).await;
    store_for(&state.pool, &format!("http://{addr}/second"), second_id).await;
    let push = push_notifier(state.pool.clone());
    let notification = Notification {
        symbol: "EURUSD".to_owned(),
        kind: "hit".to_owned(),
        price: 1.2,
        ts: 1_001,
        message: "script hit".to_owned(),
        up: true,
        decimals: 5,
    };
    push.send_to_user(second_id, &notification)
        .await
        .expect("second user");
    push.send_to_user(owner_id, &notification)
        .await
        .expect("owner");
    let paths = mock.paths.lock().await.clone();
    assert_eq!(
        paths,
        ["/second", "/owner"],
        "each user gets only their endpoint"
    );
    push.send_to_user(second_id, &notification)
        .await
        .expect("rate limited");
    assert_eq!(
        mock.paths.lock().await.len(),
        2,
        "same user stays rate limited"
    );
}

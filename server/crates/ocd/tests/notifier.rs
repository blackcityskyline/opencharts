//! Telegram delivery against a mock Bot API: retries, the link in the text,
//! and the per-symbol rate limit.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{ConnectInfo, State},
    http::{header, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Router,
};
use ocd::{
    app, db,
    notifier::{format_message, notify_all, Notification, Notifier, SendFuture, Telegram},
    AppState,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

#[derive(Clone, Default)]
struct Mock {
    calls: Arc<AtomicUsize>,
    bodies: Arc<Mutex<Vec<String>>>,
}

async fn telegram(State(mock): State<Mock>, body: Bytes) -> Response {
    let call = mock.calls.fetch_add(1, Ordering::SeqCst);
    mock.bodies
        .lock()
        .expect("bodies")
        .push(String::from_utf8_lossy(&body).into_owned());
    // The first attempt fails; the retry succeeds.
    if call == 0 {
        (StatusCode::INTERNAL_SERVER_ERROR, "try again").into_response()
    } else {
        StatusCode::OK.into_response()
    }
}

async fn mock_server() -> (SocketAddr, Mock) {
    let mock = Mock::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let served = mock.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/bot{token}/sendMessage", post(telegram))
                .with_state(served),
        )
        .await
        .expect("serve");
    });
    (addr, mock)
}

fn notification(symbol: &str) -> Notification {
    Notification {
        symbol: symbol.to_owned(),
        kind: "trendline".to_owned(),
        price: 1.08452,
        ts: 11 * 3_600 + 32 * 60,
        message: "EURUSD crossed trendline at 1.08452".to_owned(),
        up: true,
    }
}

fn telegram_for(addr: SocketAddr) -> Telegram {
    Telegram::from_lookup(|key| match key {
        "TELEGRAM_BOT_TOKEN" => Some("test-token".to_owned()),
        "TELEGRAM_CHAT_ID" => Some("424242".to_owned()),
        "OCD_PUBLIC_URL" => Some("https://box.example:3443/".to_owned()),
        _ => None,
    })
    .expect("configured")
    .with_endpoint(format!("http://{addr}"))
    .with_retry_delay(Duration::from_millis(1))
}

#[tokio::test]
async fn a_failed_attempt_is_retried_with_the_link_in_the_text() {
    let (addr, mock) = mock_server().await;
    let telegram = telegram_for(addr);

    telegram
        .send(&notification("EURUSD"))
        .await
        .expect("delivered after a retry");

    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);
    let body = mock
        .bodies
        .lock()
        .expect("bodies")
        .last()
        .cloned()
        .expect("body");
    assert!(body.contains("\"chat_id\":\"424242\""));
    assert!(body.contains("EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK"));
    assert!(body.contains("https://box.example:3443/?symbol=EURUSD"));
}

#[tokio::test]
async fn a_failed_delivery_does_not_leak_the_bot_token() {
    // Grab a port and close it: the request is refused, and the error text
    // would normally carry the URL with `/bot<TOKEN>/`.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    drop(listener);

    let telegram = telegram_for(addr);
    let error = telegram
        .send(&notification("EURUSD"))
        .await
        .expect_err("connection refused");

    let text = error.to_string();
    assert!(!text.contains("test-token"), "token leaked: {text}");
    assert!(!text.contains("/bot"), "bot path leaked: {text}");
}

#[tokio::test]
async fn a_second_alert_on_the_same_symbol_is_rate_limited() {
    let (addr, mock) = mock_server().await;
    let telegram = telegram_for(addr);

    telegram.send(&notification("EURUSD")).await.expect("first");
    telegram
        .send(&notification("EURUSD"))
        .await
        .expect("second");
    assert_eq!(
        mock.calls.load(Ordering::SeqCst),
        2,
        "cooldown sent nothing"
    );

    telegram
        .send(&notification("XAUUSD"))
        .await
        .expect("other symbol");
    assert_eq!(mock.calls.load(Ordering::SeqCst), 3);
}

struct Counting(Arc<AtomicUsize>);

impl Notifier for Counting {
    fn send<'a>(&'a self, _notification: &'a Notification) -> SendFuture<'a> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

#[tokio::test]
async fn every_configured_channel_receives_the_alert() {
    let first = Arc::new(AtomicUsize::new(0));
    let second = Arc::new(AtomicUsize::new(0));
    let notifiers: Vec<Arc<dyn Notifier>> = vec![
        Arc::new(Counting(first.clone())),
        Arc::new(Counting(second.clone())),
    ];

    let alert = notification("EURUSD");
    notify_all(&notifiers, &alert).await;

    assert_eq!(first.load(Ordering::SeqCst), 1);
    assert_eq!(second.load(Ordering::SeqCst), 1);
}

#[test]
fn the_message_without_a_public_url_has_no_link() {
    assert_eq!(
        format_message(&notification("EURUSD"), ""),
        "EURUSD ↗ crossed trendline 1.08452 · 14:32 MSK"
    );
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
        .insert(ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            40000,
        ))));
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

#[tokio::test]
async fn the_test_endpoint_sends_through_every_channel() {
    let calls = Arc::new(AtomicUsize::new(0));
    let state = AppState::new(db::open_memory().await.expect("db"), "secret")
        .with_notifiers(vec![Arc::new(Counting(calls.clone())) as Arc<dyn Notifier>]);
    let token = login(&state).await;

    let response = call(
        &state,
        request(Method::POST, "/api/notify/test", None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let reply: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(reply["sent"], 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_test_endpoint_says_how_many_channels_are_configured() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let token = login(&state).await;

    let response = call(
        &state,
        request(Method::POST, "/api/notify/test", None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let reply: Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(reply["sent"], 0);
}

#[tokio::test]
async fn the_test_endpoint_needs_a_session() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let response = call(
        &state,
        request(Method::POST, "/api/notify/test", None, None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

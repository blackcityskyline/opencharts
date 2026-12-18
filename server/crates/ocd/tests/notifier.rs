//! Telegram delivery against a mock Bot API: retries, the link in the text,
//! and the per-symbol rate limit.

use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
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
    alerts::Engine,
    app, db,
    notifier::{format_message, notify_all, Notification, Notifier, SendFuture, Telegram},
    oanda::Instrument,
    AppState, ServerEvent,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

/// `(status, retry_after)` per call; an empty queue answers 200.
type Replies = VecDeque<(u16, Option<u64>)>;

#[derive(Clone, Default)]
struct Mock {
    calls: Arc<AtomicUsize>,
    bodies: Arc<Mutex<Vec<String>>>,
    replies: Arc<Mutex<Replies>>,
}

async fn telegram(State(mock): State<Mock>, body: Bytes) -> Response {
    mock.calls.fetch_add(1, Ordering::SeqCst);
    mock.bodies
        .lock()
        .expect("bodies")
        .push(String::from_utf8_lossy(&body).into_owned());
    let (status, retry_after) = mock
        .replies
        .lock()
        .expect("replies")
        .pop_front()
        .unwrap_or((StatusCode::OK.as_u16(), None));
    let status = StatusCode::from_u16(status).expect("status");
    if status == StatusCode::TOO_MANY_REQUESTS {
        return (
            status,
            axum::Json(json!({
                "ok": false,
                "error_code": 429,
                "parameters": { "retry_after": retry_after.unwrap_or(1) }
            })),
        )
            .into_response();
    }
    status.into_response()
}

async fn mock_with(replies: Vec<(u16, Option<u64>)>) -> (SocketAddr, Mock) {
    let mock = Mock {
        replies: Arc::new(Mutex::new(replies.into())),
        ..Mock::default()
    };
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

/// A 500 on the first attempt, then success: the retry path.
async fn mock_server() -> (SocketAddr, Mock) {
    mock_with(vec![(StatusCode::INTERNAL_SERVER_ERROR.as_u16(), None)]).await
}

fn notification(symbol: &str) -> Notification {
    Notification {
        symbol: symbol.to_owned(),
        kind: "trendline".to_owned(),
        price: 1.08452,
        ts: 11 * 3_600 + 32 * 60,
        message: "EURUSD crossed trendline at 1.08452".to_owned(),
        up: true,
        decimals: 5,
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
    // The alert's own message wins over the built text.
    assert!(body.contains("EURUSD crossed trendline at 1.08452"));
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
async fn a_4xx_is_not_retried() {
    let (addr, mock) = mock_with(vec![(StatusCode::FORBIDDEN.as_u16(), None)]).await;

    telegram_for(addr)
        .send(&notification("EURUSD"))
        .await
        .expect_err("forbidden");

    assert_eq!(mock.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_429_honours_retry_after() {
    let (addr, mock) = mock_with(vec![
        (StatusCode::TOO_MANY_REQUESTS.as_u16(), Some(1)),
        (StatusCode::OK.as_u16(), None),
    ])
    .await;

    let started = Instant::now();
    telegram_for(addr)
        .send(&notification("EURUSD"))
        .await
        .expect("delivered after the wait");

    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);
    assert!(started.elapsed() >= Duration::from_millis(900));
}

#[tokio::test]
async fn a_failed_message_does_not_start_the_cooldown() {
    let (addr, mock) = mock_with(vec![
        (StatusCode::FORBIDDEN.as_u16(), None),
        (StatusCode::OK.as_u16(), None),
    ])
    .await;
    let telegram = telegram_for(addr);
    let alert = notification("EURUSD");

    assert!(telegram.send(&alert).await.is_err());
    telegram
        .send(&alert)
        .await
        .expect("second attempt is allowed");

    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);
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
async fn a_crossing_notifies_with_the_built_rounded_text() {
    let (addr, mock) = mock_with(vec![]).await;
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state.interest().set_instruments(&[Instrument {
        market_hours: None,
        name: "EUR_USD".to_owned(),
        kind: "CURRENCY".to_owned(),
        display_name: "EUR/USD".to_owned(),
        display_precision: 5,
        quote_currency: "USD".to_owned(),
        margin_rate: 0.05,
    }]);
    // A drawing with no `alertMessage`: the notifier must build the text.
    let drawings = json!([{
        "id": "h1",
        "type": "horizontal",
        "price": 1.2,
        "alertEnabled": true,
        "color": "#fff",
    }])
    .to_string();
    sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
        .bind("oc_drawings_EURUSD")
        .bind(drawings)
        .execute(&state.pool)
        .await
        .expect("kv seed");

    let notifier = Arc::new(telegram_for(addr));
    let mut engine = Engine::load(state.clone(), vec![notifier])
        .await
        .expect("engine");
    // The first tick only primes the previous mid; the second crosses 1.2.
    for (bid, ts) in [(1.19, 1_000), (1.21, 11 * 3_600 + 32 * 60)] {
        engine
            .handle(ServerEvent::Tick {
                instrument: "EURUSD".to_owned(),
                bid,
                ask: bid,
                ts,
            })
            .await;
    }

    let mut sent = None;
    for _ in 0..200 {
        if let Some(body) = mock.bodies.lock().expect("bodies").first() {
            let value: Value = serde_json::from_str(body).expect("telegram body");
            sent = Some(value["text"].as_str().expect("text").to_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        sent.expect("notification sent"),
        "EURUSD ↗ crossed horizontal 1.20000 · 14:32 MSK\nhttps://box.example:3443/?symbol=EURUSD"
    );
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
        "EURUSD crossed trendline at 1.08452"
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

#[tokio::test]
async fn two_test_notifications_within_ten_seconds_are_refused() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let token = login(&state).await;

    let first = call(
        &state,
        request(Method::POST, "/api/notify/test", None, Some(&token)),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);

    let second = call(
        &state,
        request(Method::POST, "/api/notify/test", None, Some(&token)),
    )
    .await;
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
}

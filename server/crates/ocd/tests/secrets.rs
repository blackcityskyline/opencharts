//! 39.1 — the router never leaks a stored secret.
//!
//! Stores one secret, then walks every route with a session cookie and greps
//! every response body and everything the run logged for the plaintext. The
//! store itself has no route: this proves the rest of the server does not
//! print it either.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const PLAINTEXT: &str = "sk-live-SUPER-SECRET-9f3a";

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("logs").clone()).into_owned()
    }
}

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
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

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    String::from_utf8_lossy(&bytes).into_owned()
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
    assert_eq!(response.status(), StatusCode::OK);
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

#[tokio::test]
async fn no_route_or_log_line_contains_a_stored_secret() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::TRACE)
        .try_init();

    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([9_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store.clone()));

    // The store works, and the route sweep runs with the plaintext in the DB.
    let id = store.put(None, PLAINTEXT).await.expect("put");
    assert_eq!(
        store.get(None, &id).await.expect("get").as_deref(),
        Some(PLAINTEXT)
    );
    tracing::info!("router sweep started");

    let token = login(&state).await;
    let mut bodies = Vec::new();
    let routes: Vec<(Method, &str, Option<Value>)> = vec![
        (Method::GET, "/api/health", None),
        (Method::GET, "/api/me", None),
        (Method::GET, "/api/symbols", None),
        (Method::GET, "/api/quotes", None),
        (Method::GET, "/api/kv", None),
        (Method::GET, "/api/accounts", None),
        (Method::GET, "/api/trading/state", None),
        (Method::GET, "/api/audit", None),
        (Method::GET, "/api/api-tokens", None),
        (
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Probe",
                "platform": "ctrader",
                "mode": "demo",
                "credential": PLAINTEXT,
            })),
        ),
        (Method::PUT, "/api/kv/leak_probe", Some(json!({"value": "not-a-secret"}))),
        (Method::GET, "/api/kv/leak_probe", None),
        (Method::DELETE, "/api/kv/leak_probe", None),
        (Method::GET, "/api/candles?symbol=EURUSD&timeframe=1m", None),
        (Method::GET, "/api/archive/candles?symbol=EURUSD&from=0&to=60&tf=M1", None),
        (Method::GET, "/api/archive/gaps?symbol=EURUSD", None),
        (Method::GET, "/api/archive/status", None),
        (
            Method::GET,
            "/api/stats/range?symbols=EURUSD&from=2026-01-01&to=2026-02-01&session=london&tz=Europe/London",
            None,
        ),
        (Method::GET, "/api/alerts/events", None),
        (Method::GET, "/api/push/key", None),
        (Method::POST, "/api/push/subscribe", Some(json!({"endpoint": "https://example.com"}))),
        (Method::POST, "/api/notify/test", Some(json!({}))),
        (Method::GET, "/api/nope", None),
    ];
    for (method, uri, body) in routes {
        // Rebuild the request per call to keep the closure small.
        let response = call(&state, request(method, uri, body, Some(&token))).await;
        bodies.push(text(response).await);
    }
    // A wrong login body is a response too.
    bodies.push(
        text(
            call(
                &state,
                request(
                    Method::POST,
                    "/api/login",
                    Some(json!({ "password": "wrong" })),
                    None,
                ),
            )
            .await,
        )
        .await,
    );
    bodies.push(
        text(
            call(
                &state,
                request(Method::POST, "/api/logout", None, Some(&token)),
            )
            .await,
        )
        .await,
    );

    for body in &bodies {
        assert!(
            !body.contains(PLAINTEXT),
            "a response leaked the secret: {body}"
        );
    }
    let logs = logs.text();
    assert!(!logs.is_empty(), "the log capture was wired up");
    assert!(!logs.contains(PLAINTEXT), "a log line leaked the secret");
}

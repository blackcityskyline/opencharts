//! Shared setup for the `ocd` integration tests.
//!
//! Each integration test binary compiles this module separately, so a test
//! uses only a subset of the helpers; the module-level allow keeps the unused
//! ones quiet under `clippy -D warnings`.
#![allow(dead_code)]

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, request::Builder, Method, Request, StatusCode},
    response::Response,
};
use oc_core::journal::SymbolSpec;
use ocd::{
    app,
    archive::{Archive, Candle},
    db,
    oanda::Instrument,
    source::SourceId,
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

pub const SPEC: SymbolSpec = SymbolSpec {
    tick_size: 0.0001,
    tick_value: 10.0,
    contract_size: 100_000.0,
    swap: None,
};

pub async fn trading_state(symbols: &[&str]) -> AppState {
    let mut state =
        AppState::new(db::open_memory().await.expect("db"), "secret").with_trading_idle(60);
    for symbol in symbols {
        state = state.with_symbol_spec(symbol, SPEC);
    }
    state
}

pub const OANDA_CANDLES: &str = include_str!("../../../../fixtures/oanda-eurusd-m15.json");

fn localhost(port: u16) -> ConnectInfo<SocketAddr> {
    ConnectInfo(SocketAddr::from(([127, 0, 0, 1], port)))
}

fn finish(builder: Builder, body: Body, token: Option<&str>) -> Request<Body> {
    let mut builder = builder;
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let mut request = builder.body(body).expect("request");
    request.extensions_mut().insert(localhost(40000));
    request
}

/// A JSON request from localhost, with an optional owner session cookie.
pub fn request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    finish(builder, body, token)
}

pub fn session_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: &str,
) -> Request<Body> {
    request(method, uri, body, Some(session))
}

/// A JSON request authenticated with a bearer token instead of a session.
pub fn bearer_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: &str,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    finish(builder, body, None)
}

pub fn request_bytes(
    method: Method,
    uri: &str,
    body: Option<Vec<u8>>,
    token: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    finish(builder, body.map_or_else(Body::empty, Body::from), token)
}

/// A request with the public host headers OAuth callbacks require.
pub fn request_host(
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "ocd.test")
        .header("x-forwarded-proto", "https");
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    finish(builder, body, token)
}

/// A JSON request with any combination of the cookies, bearer and account header.
#[allow(clippy::too_many_arguments)]
pub fn scoped_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: Option<&str>,
    trading: Option<&str>,
    bearer: Option<&str>,
    account: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let mut cookies = Vec::new();
    if let Some(session) = session {
        cookies.push(format!("ocd_session={session}"));
    }
    if let Some(trading) = trading {
        cookies.push(format!("ocd_trading={trading}"));
    }
    if !cookies.is_empty() {
        builder = builder.header(header::COOKIE, cookies.join("; "));
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(account) = account {
        builder = builder.header("x-ocd-account", account);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    finish(builder, body, None)
}

#[allow(clippy::too_many_arguments)]
pub fn api_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: Option<&str>,
    trading: Option<&str>,
    bearer: Option<&str>,
    account: Option<&str>,
) -> Request<Body> {
    scoped_request(method, uri, body, session, trading, bearer, account)
}

pub fn ui_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: Option<&str>,
    trading: Option<&str>,
    bearer: Option<&str>,
) -> Request<Body> {
    scoped_request(method, uri, body, session, trading, bearer, None)
}

pub fn anonymous_request(method: Method, uri: &str) -> Request<Body> {
    finish(
        Request::builder().method(method).uri(uri),
        Body::empty(),
        None,
    )
}

/// One in-memory state with the owner signed in and a second user signed in.
pub async fn two_user_state() -> (AppState, String, String) {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let owner = login_as(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login_as(&state, "second", "pw2").await;
    (state, owner, second)
}

pub async fn secret_state(key: [u8; 32]) -> AppState {
    use ocd::secrets::SecretStore;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests(key, pool.clone()));
    AppState::new(pool, "secret").with_secrets(Some(store))
}

pub fn instrument(
    name: &str,
    kind: &str,
    display_name: &str,
    display_precision: u32,
    margin_rate: f64,
) -> Instrument {
    Instrument {
        market_hours: None,
        name: name.to_owned(),
        kind: kind.to_owned(),
        display_name: display_name.to_owned(),
        display_precision,
        quote_currency: String::new(),
        margin_rate,
    }
}

pub async fn paper_account(state: &AppState, session: &str) -> String {
    let created = body(
        call(
            state,
            session_request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Paper",
                    "platform": "paper",
                    "mode": "demo",
                    "startingBalance": 10_000.0,
                    "currency": "USD",
                    "accounting": "hedging"
                })),
                session,
            ),
        )
        .await,
    )
    .await;
    created["id"].as_str().expect("account id").to_owned()
}

pub async fn read_http_headers<R: tokio::io::AsyncRead + Unpin>(socket: &mut R) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut seen = Vec::new();
    let mut chunk = [0_u8; 512];
    while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        seen.extend_from_slice(&chunk[..read]);
    }
    Some(seen)
}

pub async fn ws_frame_length(stream: &mut tokio::net::TcpStream, mut length: u64) -> u64 {
    use tokio::io::AsyncReadExt;
    if length == 126 {
        let mut bytes = [0u8; 2];
        stream.read_exact(&mut bytes).await.expect("length");
        length = u64::from(u16::from_be_bytes(bytes));
    } else if length == 127 {
        let mut bytes = [0u8; 8];
        stream.read_exact(&mut bytes).await.expect("length");
        length = u64::from_be_bytes(bytes);
    }
    length
}

pub async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

pub async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

pub async fn body_of(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes).expect("json body")
}

pub async fn json(response: Response) -> Value {
    body_of(response).await
}

pub async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("body");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Returns the named non-empty cookie value from a response, if present.
pub fn cookie(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| {
            let pair = value.split(';').next()?;
            (key_value(pair, name)).map(|value| value.to_owned())
        })
}

fn key_value<'a>(pair: &'a str, wanted: &str) -> Option<&'a str> {
    let (key, value) = pair.split_once('=')?;
    (key == wanted && !value.is_empty()).then_some(value)
}

pub fn session_cookie(response: &Response) -> String {
    cookie(response, "ocd_session").expect("session cookie")
}

pub fn trading_cookie(response: &Response) -> String {
    cookie(response, "ocd_trading").expect("trading cookie")
}

pub async fn login_response(state: &AppState) -> Response {
    call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"password": "secret"})),
            None,
        ),
    )
    .await
}

pub async fn login_as_response(state: &AppState, name: &str, password: &str) -> Response {
    call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"name": name, "password": password})),
            None,
        ),
    )
    .await
}

pub async fn login(state: &AppState) -> String {
    let response = login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK, "login");
    session_cookie(&response)
}

pub async fn login_as(state: &AppState, name: &str, password: &str) -> String {
    let response = login_as_response(state, name, password).await;
    assert_eq!(response.status(), StatusCode::OK, "login as {name}");
    session_cookie(&response)
}

pub async fn unlock_response(state: &AppState, session: &str) -> Response {
    call(
        state,
        session_request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "123456"})),
            session,
        ),
    )
    .await
}

pub async fn mock_oanda() -> SocketAddr {
    use std::sync::OnceLock;
    static ADDR: OnceLock<SocketAddr> = OnceLock::new();
    if let Some(addr) = ADDR.get() {
        return *addr;
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{OANDA_CANDLES}",
                    OANDA_CANDLES.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    let _ = ADDR.set(addr);
    addr
}

pub async fn seeded_candles(bars: Vec<Candle>) -> (AppState, Vec<Candle>) {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    state.interest().set_source_instruments(
        SourceId::Oanda,
        &[instrument("EUR_USD", "CURRENCY", "EUR/USD", 5, 0.02)],
    );
    Archive::new(pool)
        .write_m1("oanda", "EURUSD", "1e-5", &bars)
        .await
        .expect("seed");
    (state, bars)
}

/// One subscriber per test process; tests run in parallel and share the buffer.
pub fn logs() -> &'static Logs {
    static LOGS: OnceLock<Logs> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Logs::default();
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(logs.clone())
            .with_max_level(tracing::Level::TRACE)
            .try_init();
        logs
    })
}

#[derive(Clone, Default)]
pub struct Logs(pub Arc<Mutex<Vec<u8>>>);

impl Logs {
    pub fn text(&self) -> String {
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

/// A signed-in owner session for a test that does not need the cookie helper.
pub async fn login_session(state: &AppState) -> String {
    let response = login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    session_cookie(&response)
}

/// Add the account header to one request.
pub fn account_header(mut request: Request<Body>, account: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

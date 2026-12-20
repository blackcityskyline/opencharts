//! 50.4 — the source registry.
//!
//! Four properties: every kind round-trips through the routes, no route, log
//! line or audit row carries a field value, the environment import happens
//! once, and deleting (or disabling) a row stops its feed within one poll.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, State as AxumState},
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use ocd::{app, config::Config, db, secrets::SecretStore, sources, wiring, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const PLAINTEXT: &str = "tok-live-SUPER-SECRET-4c1d";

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

async fn owner_id(state: &AppState) -> i64 {
    ocd::users::ensure_owner(&state.pool, &ocd::sources::owner())
        .await
        .expect("owner")
}

async fn state() -> (AppState, Arc<SecretStore>) {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([7_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store.clone()));
    (state, store)
}

async fn create(state: &AppState, token: &str, body: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(Method::POST, "/api/sources", Some(body), Some(token)),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

#[tokio::test]
async fn every_kind_round_trips_through_the_registry() {
    let (state, _store) = state().await;
    let token = login(&state).await;

    let (status, oanda) = create(
        &state,
        &token,
        json!({
            "kind": "oanda",
            "label": "OANDA practice",
            "environment": "practice",
            "fields": { "token": PLAINTEXT, "account": "101-004-1-001" }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{oanda}");

    let (status, binance) = create(
        &state,
        &token,
        json!({ "kind": "binance", "label": "Binance" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{binance}");
    let (status, bybit) =
        create(&state, &token, json!({ "kind": "bybit", "label": "Bybit" })).await;
    assert_eq!(status, StatusCode::OK, "{bybit}");
    let (status, ctrader) = create(
        &state,
        &token,
        json!({
            "kind": "ctrader",
            "label": "Pepperstone demo",
            "environment": "demo",
            "fields": {
                "client_id": "1234",
                "client_secret": PLAINTEXT,
                "access_token": PLAINTEXT
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ctrader}");

    // A stored row reports only that it has a secret.
    assert_eq!(oanda["hasSecret"], json!(true), "{oanda}");
    assert_eq!(oanda["environment"], json!("practice"));
    assert_eq!(binance["hasSecret"], json!(false), "{binance}");
    assert_eq!(ctrader["environment"], json!("demo"));
    assert!(oanda.get("secretId").is_none(), "{oanda}");

    let listed = text(
        call(
            &state,
            request(Method::GET, "/api/sources", None, Some(&token)),
        )
        .await,
    )
    .await;
    let rows: Value = serde_json::from_str(&listed).expect("list");
    assert_eq!(rows.as_array().expect("rows").len(), 4, "{listed}");
    let kinds: Vec<&str> = rows
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["kind"].as_str().expect("kind"))
        .collect();
    assert_eq!(kinds, ["oanda", "binance", "bybit", "ctrader"]);

    // The declarations are data: the form renders them, so the field set is the
    // contract and an unknown key is a client bug worth refusing.
    let catalog = text(
        call(
            &state,
            request(Method::GET, "/api/sources/kinds", None, Some(&token)),
        )
        .await,
    )
    .await;
    let catalog: Value = serde_json::from_str(&catalog).expect("kinds");
    let oanda = catalog
        .as_array()
        .expect("kinds")
        .iter()
        .find(|kind| kind["id"] == json!("oanda"))
        .expect("oanda kind");
    let fields = oanda["fields"].as_array().expect("fields");
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0]["key"], json!("token"));
    assert_eq!(fields[0]["secret"], json!(true));
    assert_eq!(fields[1]["secret"], json!(false));

    let (status, error) = create(
        &state,
        &token,
        json!({ "kind": "oanda", "label": "Typo", "fields": { "tokn": "x", "account": "a" } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("tokn"),
        "{error}"
    );

    // The same label twice would make `oanda.<label>:` ambiguous.
    let (status, duplicate) = create(
        &state,
        &token,
        json!({ "kind": "binance", "label": "Binance" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{duplicate}");

    // A missing required field is refused before a row exists.
    let (status, missing) =
        create(&state, &token, json!({ "kind": "oanda", "label": "Half" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{missing}");
}

#[tokio::test]
async fn no_response_log_or_audit_line_contains_a_field_value() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::TRACE)
        .try_init();

    let (state, store) = state().await;
    // The ctrader test below must not reach the real venue: a closed local port
    // answers the socket and the claim stays hermetic.
    state.set_ctrader_url("ws://127.0.0.1:9");
    let token = login(&state).await;

    let (status, row) = create(
        &state,
        &token,
        json!({
            "kind": "oanda",
            "label": "OANDA practice",
            "fields": { "token": PLAINTEXT, "account": "101-004-1-001" }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{row}");
    let id = row["id"].as_str().expect("id").to_owned();
    let (status, pepperstone) = create(
        &state,
        &token,
        json!({
            "kind": "ctrader",
            "label": "Pepperstone",
            "fields": { "client_id": "1234", "client_secret": PLAINTEXT, "access_token": PLAINTEXT }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pepperstone}");
    let pepperstone = pepperstone["id"].as_str().expect("id").to_owned();
    // The credential really is stored, encrypted.
    let row: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT secret_id, user_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_optional(&state.pool)
            .await
            .expect("row");
    let (secret_id, user_id) = row.expect("secret id");
    // 69.7: the ciphertext takes its owner's key.
    assert_eq!(
        store
            .get(user_id, &secret_id)
            .await
            .expect("get")
            .expect("stored"),
        json!({ "token": PLAINTEXT, "account": "101-004-1-001" }).to_string()
    );

    let mut bodies = Vec::new();
    for (method, uri, body) in [
        (Method::GET, "/api/sources".to_owned(), None),
        (Method::GET, "/api/sources/kinds".to_owned(), None),
        (
            Method::PATCH,
            format!("/api/sources/{id}"),
            Some(json!({ "label": "Renamed" })),
        ),
        // The ctrader row is tested too (31.2): the handshake fails at the
        // closed port, and neither the answer nor the log may hold its secret.
        (
            Method::POST,
            format!("/api/sources/{pepperstone}/test"),
            None,
        ),
    ] {
        bodies.push(text(call(&state, request(method, &uri, body, Some(&token))).await).await);
    }
    let (status, removed) = {
        let response = call(
            &state,
            request(
                Method::DELETE,
                &format!("/api/sources/{id}"),
                None,
                Some(&token),
            ),
        )
        .await;
        (response.status(), text(response).await)
    };
    assert_eq!(status, StatusCode::OK, "{removed}");
    bodies.push(removed);

    let log_text = logs.text();
    let audit: Vec<(String, String)> = sqlx::query_as("SELECT action, detail_json FROM audit")
        .fetch_all(&state.pool)
        .await
        .expect("audit");
    let audit_text: String = audit
        .into_iter()
        .map(|(action, detail)| format!("{action} {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(audit_text.contains("source.create"), "{audit_text}");

    for (what, haystack) in [
        ("a response", bodies.join("\n")),
        ("the log", log_text),
        ("an audit row", audit_text),
    ] {
        assert!(
            !haystack.contains(PLAINTEXT),
            "{what} carries the field value: {haystack}"
        );
    }
}

#[tokio::test]
async fn the_environment_import_happens_once() {
    let (state, _store) = state().await;
    let env = |key: &str| match key {
        "OANDA_TOKEN" => Some(PLAINTEXT.to_owned()),
        "OANDA_ACCOUNT_ID" => Some("101-004-1-001".to_owned()),
        _ => None,
    };
    assert_eq!(sources::import_env(&state, env).await.expect("import"), 3);

    let rows = sources::rows(&state.pool, owner_id(&state).await)
        .await
        .expect("rows");
    let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(labels, ["OANDA", "Binance", "Bybit"]);

    // A second start imports nothing: the marker is the gate, not the values.
    assert_eq!(sources::import_env(&state, env).await.expect("import"), 0);
    assert_eq!(
        sources::rows(&state.pool, owner_id(&state).await)
            .await
            .expect("rows")
            .len(),
        3,
    );

    // The environment is ignored afterwards, even when it changes.
    let changed = |key: &str| match key {
        "OANDA_TOKEN" => Some("another-token".to_owned()),
        "OANDA_ACCOUNT_ID" => Some("101-004-9-009".to_owned()),
        _ => None,
    };
    assert_eq!(
        sources::import_env(&state, changed).await.expect("import"),
        0
    );
    let oanda = sources::rows(&state.pool, owner_id(&state).await)
        .await
        .expect("rows")
        .into_iter()
        .find(|row| row.kind == "oanda")
        .expect("oanda row");
    let fields = sources::credential(&state, &oanda)
        .await
        .expect("credential")
        .expect("fields");
    assert_eq!(fields["token"], json!(PLAINTEXT));
}

#[tokio::test]
async fn without_a_master_key_the_environment_is_not_imported() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let env = |key: &str| match key {
        "OANDA_TOKEN" => Some(PLAINTEXT.to_owned()),
        "OANDA_ACCOUNT_ID" => Some("101-004-1-001".to_owned()),
        _ => None,
    };
    assert_eq!(sources::import_env(&state, env).await.expect("import"), 0);
    assert!(sources::rows(&state.pool, owner_id(&state).await)
        .await
        .expect("rows")
        .is_empty());
    // No marker: once a key file exists, the next start imports.
    let marker: Option<(String,)> = sqlx::query_as("SELECT value FROM meta WHERE key = ?")
        .bind(sources::ENV_MARKER)
        .fetch_optional(&state.pool)
        .await
        .expect("meta");
    assert!(marker.is_none());
}

#[tokio::test]
async fn deleting_a_source_stops_its_feed_within_one_poll() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let (_, binance) = create(
        &state,
        &token,
        json!({ "kind": "binance", "label": "Binance" }),
    )
    .await;
    let (_, bybit) = create(&state, &token, json!({ "kind": "bybit", "label": "Bybit" })).await;
    let binance_id = binance["id"].as_str().expect("id").to_owned();
    let bybit_id = bybit["id"].as_str().expect("id").to_owned();

    let config = Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
        .expect("config");
    let mut feeds = wiring::Feeds::new();
    let installed = feeds.poll(&state, &config).await;
    assert_eq!(
        installed,
        [
            ocd::source::SourceId::BinanceSpot,
            ocd::source::SourceId::BinancePerp,
            ocd::source::SourceId::BybitSpot,
            ocd::source::SourceId::BybitLinear
        ]
    );
    assert_eq!(
        feeds.running(),
        8,
        "one instrument refresh and one supervisor per source"
    );

    // Deleting a row is one poll away from a dead feed.
    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/sources/{binance_id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let installed = feeds.poll(&state, &config).await;
    assert_eq!(
        installed,
        [
            ocd::source::SourceId::BybitSpot,
            ocd::source::SourceId::BybitLinear
        ]
    );
    assert!(state.source(ocd::source::SourceId::BinanceSpot).is_none());

    // Disabling the last venue stops it too; the row stays for the screen.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{bybit_id}"),
            Some(json!({ "enabled": false })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(feeds.poll(&state, &config).await.is_empty());
    assert_eq!(feeds.running(), 0);
    assert_eq!(
        sources::rows(&state.pool, owner_id(&state).await)
            .await
            .expect("rows")
            .len(),
        1
    );
}

// ── 50.5: the feed set reads its keys from the registry ──────────────────────

/// A stand-in OANDA: records the bearer token of every request and answers the
/// two endpoints the feed and `/api/candles` use.
#[derive(Clone, Default)]
struct MockOanda {
    tokens: Arc<Mutex<Vec<String>>>,
    calls: Arc<AtomicUsize>,
    refuse: bool,
}

impl MockOanda {
    async fn start(refuse: bool) -> (Self, String) {
        let mock = MockOanda {
            refuse,
            ..MockOanda::default()
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let served = Router::new()
            .route("/v3/accounts/{account}/instruments", get(instruments))
            .route("/v3/instruments/{instrument}/candles", get(candles))
            .with_state(mock.clone());
        tokio::spawn(async move {
            axum::serve(listener, served).await.expect("serve");
        });
        (mock, format!("http://{address}"))
    }

    fn tokens(&self) -> Vec<String> {
        self.tokens.lock().expect("tokens").clone()
    }
}

fn bearer(headers: &HeaderMap) -> String {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

async fn instruments(AxumState(mock): AxumState<MockOanda>, headers: HeaderMap) -> Response {
    mock.calls.fetch_add(1, Ordering::SeqCst);
    mock.tokens.lock().expect("tokens").push(bearer(&headers));
    if mock.refuse {
        return (StatusCode::UNAUTHORIZED, "no").into_response();
    }
    Json(json!({
        "instruments": [{
            "name": "EUR_USD",
            "type": "CURRENCY",
            "displayName": "EUR/USD",
            "displayPrecision": 5,
            "marginRate": "0.05"
        }]
    }))
    .into_response()
}

async fn candles(AxumState(mock): AxumState<MockOanda>, headers: HeaderMap) -> Response {
    mock.tokens.lock().expect("tokens").push(bearer(&headers));
    Json(json!({ "candles": [] })).into_response()
}

/// 69.7: a source belongs to its user, so two users may use the same label;
/// the unique index is per user, not global.
#[tokio::test]
async fn two_users_may_label_a_source_the_same() {
    let (state, _store) = state().await;
    let owner = login(&state).await;
    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": "second", "password": "pw2" })),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let second = response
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
        .to_owned();

    let (status, _) = create(
        &state,
        &owner,
        json!({ "kind": "binance", "label": "Binance" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, refused) = create(
        &state,
        &second,
        json!({ "kind": "binance", "label": "Binance" }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the second user was refused his own label: {refused}"
    );

    // Each user lists his own row and only it.
    for token in [&owner, &second] {
        let response = call(
            &state,
            request(Method::GET, "/api/sources", None, Some(token)),
        )
        .await;
        let rows: Value = serde_json::from_str(&text(response).await).expect("rows");
        let rows = rows.as_array().expect("rows");
        assert_eq!(rows.len(), 1, "{rows:?}");
    }
}

/// The registry row's token reaches the next request, and a replaced token
/// reaches the one after that: no restart between them.
#[tokio::test]
async fn a_changed_token_is_used_on_the_next_request() {
    let (mock, base) = MockOanda::start(false).await;
    let (state, _store) = state().await;
    state.interest().set_base(["EURUSD".to_owned()]);
    let token = login(&state).await;

    let (status, row) = create(
        &state,
        &token,
        json!({
            "kind": "oanda",
            "label": "OANDA",
            "fields": { "token": "old-token", "account": "101-004-1-001" }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{row}");
    let id = row["id"].as_str().expect("id").to_owned();

    let config = Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
        .expect("config");
    let mut feeds = wiring::Feeds::new().with_oanda_base(&base);
    feeds.poll(&state, &config).await;
    wait_for_instruments(&state).await;

    let candles_uri = "/api/candles?symbol=EURUSD&timeframe=1h&limit=1";
    let response = call(
        &state,
        request(Method::GET, candles_uri, None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        mock.tokens().last().map(String::as_str),
        Some("Bearer old-token")
    );

    // Re-keying the row is enough: the next poll rebuilds the source, and the
    // very next request carries the new token.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({
                "fields": { "token": "new-token", "account": "101-004-1-001" }
            })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    wait_for_instruments(&state).await;

    let response = call(
        &state,
        request(Method::GET, candles_uri, None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        mock.tokens().last().map(String::as_str),
        Some("Bearer new-token")
    );

    // Disabling the last OANDA row clears the live client too: a removed
    // source must not keep serving candles through its old credentials.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "enabled": false })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    assert!(
        state.oanda().is_none(),
        "a disabled OANDA row left its client live"
    );
    assert!(state.source(ocd::source::SourceId::Oanda).is_none());
}

#[tokio::test]
async fn a_failed_source_query_does_not_fall_back_to_environment_feeds() {
    let (state, _store) = state().await;
    owner_id(&state).await;
    let config = Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
        .expect("config");
    let mut feeds = wiring::Feeds::new();
    sqlx::query("DROP TABLE sources")
        .execute(&state.pool)
        .await
        .expect("drop sources");
    let installed = feeds.poll(&state, &config).await;
    assert!(
        installed.is_empty(),
        "the failed query installed env feeds: {installed:?}"
    );
    assert_eq!(feeds.running(), 0);
}

/// A wrong key is a fact, not a transient fault: the row says `auth failed` and
/// the refresh loop stops instead of hammering the venue.
#[tokio::test]
async fn a_wrong_token_marks_the_row_and_stops_retrying() {
    let (mock, base) = MockOanda::start(true).await;
    let (state, _store) = state().await;
    let token = login(&state).await;
    let (_, row) = create(
        &state,
        &token,
        json!({
            "kind": "oanda",
            "label": "OANDA",
            "fields": { "token": "bad", "account": "101-004-1-001" }
        }),
    )
    .await;
    let id = row["id"].as_str().expect("id").to_owned();

    let config = Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
        .expect("config");
    let mut feeds = wiring::Feeds::new().with_oanda_base(&base);
    feeds.poll(&state, &config).await;

    let mut status = String::new();
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        status = sources::rows(&state.pool, owner_id(&state).await)
            .await
            .expect("rows")
            .into_iter()
            .find(|row| row.id == id)
            .expect("row")
            .status;
        if status == "auth failed" {
            break;
        }
    }
    assert_eq!(status, "auth failed");
    // One refused call, then silence: waiting cannot fix a key.
    tokio::time::sleep(std::time::Duration::from_millis(1_000)).await;
    assert_eq!(mock.calls.load(Ordering::SeqCst), 1);
}

async fn wait_for_instruments(state: &AppState) {
    for _ in 0..100 {
        if state
            .interest()
            .cached_instruments(ocd::source::SourceId::Oanda)
            .is_some()
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the instrument list never landed");
}

// ── 50.7: rows belong to one owner ──────────────────────────────────────────

/// One password means one owner today, but the row carries the owner and every
/// query filters by it: another owner's id is not found, its status is not
/// changed, and its disabled flag does not hide the row from its owner.
#[tokio::test]
async fn two_owners_cannot_see_or_use_each_others_rows() {
    let (state, _store) = state().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    // Direct inserts, not `ensure_owner`: that helper renames a lone row when
    // the configured owner changes name, which is not creating a second user.
    let alice_id: i64 =
        sqlx::query_scalar("INSERT INTO users (name, created_at) VALUES ('alice', ?) RETURNING id")
            .bind(now)
            .fetch_one(&state.pool)
            .await
            .expect("alice user");
    let bob_user: i64 =
        sqlx::query_scalar("INSERT INTO users (name, created_at) VALUES ('bob', ?) RETURNING id")
            .bind(now)
            .fetch_one(&state.pool)
            .await
            .expect("bob user");
    for (id, owner, user_id, enabled, status) in [
        ("alice-oanda", "alice", alice_id, 1, "ok"),
        ("bob-bybit", "bob", bob_user, 0, "auth failed"),
    ] {
        sqlx::query(
            "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, \
             status, created_at, updated_at, user_id) VALUES (?, ?, ?, ?, '', ?, NULL, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(owner)
        .bind(if owner == "alice" { "oanda" } else { "bybit" })
        .bind(if owner == "alice" { "OANDA" } else { "Bybit" })
        .bind(enabled)
        .bind(status)
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .expect("insert");
    }

    let alice = sources::rows(&state.pool, alice_id).await.expect("alice");
    assert_eq!(
        alice.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["alice-oanda"]
    );
    let bob = sources::rows(&state.pool, bob_user).await.expect("bob");
    assert_eq!(
        bob.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["bob-bybit"]
    );
    // A disabled row still shows to its owner; it is only absent from the feed.
    assert!(sources::enabled(&state.pool, bob_user)
        .await
        .expect("bob")
        .is_empty());
    assert_eq!(
        sources::enabled(&state.pool, alice_id)
            .await
            .expect("alice")
            .len(),
        1
    );

    // "Use" is a lookup by `(owner, id)`: bob's id does not resolve for alice.
    assert!(sources::one(&state.pool, alice_id, "bob-bybit")
        .await
        .expect("lookup")
        .is_none());
    assert!(sources::one(&state.pool, bob_user, "bob-bybit")
        .await
        .expect("lookup")
        .is_some());

    // Even a write keyed only by id is scoped: alice's status write cannot land
    // on bob's row.
    sources::set_status(&state.pool, alice_id, "bob-bybit", "ok")
        .await
        .expect("status");
    let status = sources::one(&state.pool, bob_user, "bob-bybit")
        .await
        .expect("lookup")
        .expect("row")
        .status;
    assert_eq!(status, "auth failed");
}

// ── 50.8: broker-neutral names ─────────────────────────────────────────────

/// The kind is `cTrader`, full stop: Pepperstone is the owner's first broker,
/// not the name of the protocol. The row's label is the user's own text, and a
/// second ctrader row takes its symbol prefix from that label.
#[tokio::test]
async fn a_ctrader_source_is_named_by_its_label_not_by_a_broker() {
    let (state, _store) = state().await;
    let token = login(&state).await;

    let kinds = call(
        &state,
        request(Method::GET, "/api/sources/kinds", None, Some(&token)),
    )
    .await;
    let kinds: Value = serde_json::from_str(&text(kinds).await).expect("kinds");
    let ctrader = kinds
        .as_array()
        .expect("kinds")
        .iter()
        .find(|kind| kind["id"] == "ctrader")
        .expect("ctrader kind")
        .clone();
    assert_eq!(ctrader["label"], "cTrader");
    assert!(
        !ctrader.to_string().contains("Pepperstone"),
        "the kind still names a broker: {ctrader}"
    );

    // Any label is stored and listed exactly as typed.
    let (status, first) = create(
        &state,
        &token,
        json!({
            "kind": "ctrader",
            "label": "FTMO live",
            "environment": "live",
            "fields": {
                "client_id": "app-1",
                "client_secret": "cli-secret",
                "access_token": "tok",
            },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["label"], "FTMO live");

    let (status, second) = create(
        &state,
        &token,
        json!({
            "kind": "ctrader",
            "label": "Pepperstone demo / 1",
            "environment": "demo",
            "fields": {
                "client_id": "app-2",
                "client_secret": "cli-secret",
                "access_token": "tok",
            },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");

    let rows = sources::rows(&state.pool, owner_id(&state).await)
        .await
        .expect("rows");
    let listed: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
    assert!(listed.contains(&"FTMO live"), "{listed:?}");
    assert!(listed.contains(&"Pepperstone demo / 1"), "{listed:?}");

    // The first ctrader row keeps the bare `ctrader:` prefix the roadmap and
    // `scripts/smoke.sh` use; the next one is `ctrader.<label>:` with the label
    // cut down to something a symbol id can carry.
    let of_kind: Vec<_> = rows.iter().filter(|row| row.kind == "ctrader").collect();
    assert_eq!(sources::namespace(&rows, of_kind[0]), "ctrader:");
    assert_eq!(
        sources::namespace(&rows, of_kind[1]),
        "ctrader.pepperstone-demo-1:"
    );
}

/// 50.9: a row carries its own symbol list, an empty one means the kind's
/// defaults, and a name the venue does not list is refused with its nearest
/// neighbours instead of being stored and silently never streaming.
#[tokio::test]
async fn a_symbol_list_is_stored_and_an_unknown_name_is_refused_with_its_nearest() {
    use ocd::oanda::Instrument;
    use ocd::source::SourceId;

    let (state, _store) = state().await;
    let instrument = |name: &str| Instrument {
        market_hours: None,
        name: name.to_owned(),
        kind: "FOREX".to_owned(),
        display_name: name.to_owned(),
        display_precision: 5,
        quote_currency: String::new(),
        margin_rate: 0.0,
    };
    state.interest().set_source_instruments(
        SourceId::Ctrader,
        &[
            instrument("EURUSD"),
            instrument("GBPUSD"),
            instrument("XAUUSD"),
        ],
    );
    let token = login(&state).await;

    let (status, created) = create(
        &state,
        &token,
        json!({
            "kind": "ctrader",
            "label": "Pepperstone demo",
            "environment": "demo",
            "fields": {
                "client_id": "1234",
                "client_secret": PLAINTEXT,
                "access_token": PLAINTEXT
            },
            "symbols": ["ctrader:EURUSD", "ctrader:XAUUSD"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        created["symbols"],
        json!(["ctrader:EURUSD", "ctrader:XAUUSD"])
    );
    let id = created["id"].as_str().expect("id").to_owned();

    // A typo is named, and the answer says what the venue does list.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:EURUSDD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = text(response).await;
    assert!(body.contains("ctrader:EURUSDD"), "{body}");
    assert!(body.contains("ctrader:EURUSD"), "{body}");

    // An id from another venue is not a ctrader symbol either.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["binance:BTCUSDT"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // A clean list replaces the old one; empty means the defaults again.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:GBPUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&text(response).await).expect("row");
    assert_eq!(body["symbols"], json!(["ctrader:GBPUSD"]));

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": [] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&text(response).await).expect("row");
    assert_eq!(body["symbols"], json!([]), "empty = the kind's defaults");

    // A settings list is hand-written: a body of thousands is refused before
    // the nearest-name search runs.
    let many: Vec<String> = (0..201).map(|n| format!("ctrader:S{n}")).collect();
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": many })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = text(response).await;
    assert!(body.contains("at most 200"), "{body}");
}

/// 53.5 — `/api/sources` carries the newest tick per row, so the Sources page
/// can say "tick 4 s ago" or "no tick yet" without a second request.
#[tokio::test]
async fn the_list_carries_the_last_tick_time_per_source() {
    let (state, _store) = state().await;
    let token = login(&state).await;
    let (status, binance) = create(
        &state,
        &token,
        json!({"kind": "binance", "label": "Binance"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = binance["id"].as_str().expect("id").to_owned();

    let list = || async {
        let body = text(
            call(
                &state,
                request(Method::GET, "/api/sources", None, Some(&token)),
            )
            .await,
        )
        .await;
        serde_json::from_str::<Value>(&body).expect("list")
    };
    let before = list().await;
    assert!(before[0]["lastTick"].is_null(), "{before}");

    state.record_tick(&id);
    let after = list().await;
    assert!(after[0]["lastTick"].is_i64(), "{after}");
}

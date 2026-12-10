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

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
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
    let secret_id: Option<(String,)> = sqlx::query_as("SELECT secret_id FROM sources WHERE id = ?")
        .bind(&id)
        .fetch_optional(&state.pool)
        .await
        .expect("row");
    let secret_id = secret_id.expect("secret id").0;
    assert_eq!(
        store.get(&secret_id).await.expect("get").expect("stored"),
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
        // The ctrader kind has no connection test yet (50.1), so this answers
        // without reaching a venue: the grep stays hermetic.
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

    let rows = sources::rows(&state.pool).await.expect("rows");
    let labels: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(labels, ["OANDA", "Binance", "Bybit"]);

    // A second start imports nothing: the marker is the gate, not the values.
    assert_eq!(sources::import_env(&state, env).await.expect("import"), 0);
    assert_eq!(sources::rows(&state.pool).await.expect("rows").len(), 3,);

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
    let oanda = sources::rows(&state.pool)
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
    assert!(sources::rows(&state.pool).await.expect("rows").is_empty());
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
    assert_eq!(sources::rows(&state.pool).await.expect("rows").len(), 1);
}

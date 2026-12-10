//! 50.1 — cTrader credentials in the account store, against a fake venue.
//!
//! The fake pins the handshake order from docs/CTRADER.md, answers the account
//! list, and refuses a stale token once so the in-protocol refresh runs. Four
//! claims: a created account tests and lists the fake's accounts, a refreshed
//! pair is persisted and used on the next start, no response/log/audit line
//! carries a secret or a token, and the environment seeds only when no
//! `ctrader` row exists.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body},
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State as AxumState,
    },
    http::{header, Method, Request, StatusCode},
    response::Response,
    routing::any,
    Router,
};
use ocd::{accounts, app, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const ACCESS: &str = "tok-LIVE-SECRET-7fa2";
const REFRESH: &str = "ref-LIVE-SECRET-9c31";
const CLIENT_SECRET: &str = "cli-LIVE-SECRET-2b88";
const FRESH_ACCESS: &str = "tok-FRESH-55de";
const FRESH_REFRESH: &str = "ref-FRESH-81aa";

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
    let store = Arc::new(SecretStore::for_tests([9_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store.clone()));
    (state, store)
}

/// The fake venue: records every payload type in order and every access token
/// it is shown, and answers the four messages the handshake uses.
#[derive(Clone)]
struct Fake {
    frames: Arc<Mutex<Vec<u16>>>,
    tokens: Arc<Mutex<Vec<String>>>,
    /// The token the account list accepts first; anything else means the
    /// client has to refresh.
    accept: String,
    /// Answer `2173` with an error instead of a pair: the refresh token itself
    /// is dead and only the owner can fix it.
    refuse_refresh: bool,
}

impl Fake {
    fn new(accept: &str) -> Self {
        Self {
            frames: Arc::default(),
            tokens: Arc::default(),
            accept: accept.to_owned(),
            refuse_refresh: false,
        }
    }

    fn refusing_refresh(accept: &str) -> Self {
        Self {
            refuse_refresh: true,
            ..Self::new(accept)
        }
    }

    fn frames(&self) -> Vec<u16> {
        self.frames.lock().expect("frames").clone()
    }

    fn tokens(&self) -> Vec<String> {
        self.tokens.lock().expect("tokens").clone()
    }

    async fn start(accept: &str) -> (Self, String) {
        Self::serve(Fake::new(accept)).await
    }

    async fn start_refusing_refresh(accept: &str) -> (Self, String) {
        Self::serve(Fake::refusing_refresh(accept)).await
    }

    async fn serve(fake: Self) -> (Self, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let served = Router::new()
            .route("/", any(upgrade))
            .with_state(fake.clone());
        tokio::spawn(async move {
            axum::serve(listener, served).await.expect("serve");
        });
        (fake, format!("ws://{address}"))
    }
}

async fn upgrade(AxumState(fake): AxumState<Fake>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| converse(socket, fake))
}

async fn converse(mut socket: WebSocket, fake: Fake) {
    while let Some(Ok(message)) = socket.recv().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let kind = message["payloadType"].as_u64().unwrap_or(0) as u16;
        fake.frames.lock().expect("frames").push(kind);
        let id = message["clientMsgId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let payload = message.get("payload").cloned().unwrap_or(json!({}));
        let (reply_type, reply) = match kind {
            2100 => (2101, json!({})),
            51 => (51, json!({})),
            2149 => {
                let token = payload["accessToken"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                fake.tokens.lock().expect("tokens").push(token.clone());
                if token == fake.accept {
                    (
                        2150,
                        json!({
                            "ctidTraderAccount": [
                                {
                                    "ctidTraderAccountId": 4242,
                                    "isLive": false,
                                    "traderLogin": 4292228,
                                    "brokerTitleShort": "Pepperstone"
                                },
                                {
                                    "ctidTraderAccountId": 4343,
                                    "isLive": true,
                                    "traderLogin": 4292229,
                                    "brokerTitleShort": "Pepperstone"
                                }
                            ]
                        }),
                    )
                } else {
                    (
                        2142,
                        json!({
                            "errorCode": "CH_ACCESS_TOKEN_INVALID",
                            "description": "the access token expired"
                        }),
                    )
                }
            }
            2173 if fake.refuse_refresh => (
                2142,
                json!({
                    "errorCode": "CH_ACCESS_TOKEN_INVALID",
                    "description": "the refresh token is no longer valid"
                }),
            ),
            2173 => (
                2174,
                json!({
                    "accessToken": FRESH_ACCESS,
                    "refreshToken": FRESH_REFRESH,
                    "expiresIn": 2628000,
                    "tokenType": "bearer"
                }),
            ),
            2102 => (2103, json!({})),
            _ => (0, json!({})),
        };
        if reply_type == 0 {
            continue;
        }
        let frame = json!({
            "clientMsgId": id,
            "payloadType": reply_type,
            "payload": reply,
        });
        if socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
    }
}

fn credential(access: &str) -> Value {
    json!({
        "client_id": "app-1",
        "client_secret": CLIENT_SECRET,
        "access_token": access,
        "refresh_token": REFRESH,
        "environment": "demo"
    })
}

async fn create(state: &AppState, token: &str, credential: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Pepperstone demo",
                "platform": "ctrader",
                "mode": "demo",
                "credential": credential
            })),
            Some(token),
        ),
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
async fn a_ctrader_account_tests_and_lists_the_fake_accounts() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;

    let (status, created) = create(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    // The wire shape says nothing about the value, only that it exists.
    assert_eq!(created["hasSecret"], json!(true));
    assert!(created.get("credential").is_none(), "{created}");

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("test result");
    assert_eq!(result["ok"], json!(true), "{body}");
    let accounts = result["accounts"].as_array().expect("accounts");
    assert_eq!(accounts.len(), 2, "{body}");
    assert_eq!(accounts[0]["traderLogin"], json!(4292228));
    assert_eq!(accounts[0]["isLive"], json!(false));
    assert_eq!(accounts[0]["brokerTitleShort"], json!("Pepperstone"));
    assert_eq!(accounts[1]["isLive"], json!(true));

    // The account list was asked before the account auth, and the token was
    // accepted as stored (no refresh on the happy path).
    assert_eq!(fake.frames(), [2100, 2149, 2102]);
    assert_eq!(fake.tokens(), [ACCESS]);

    // The card metadata is filled from the secret, and the pick persisted.
    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["connected"], json!(true), "{body}");
    assert_eq!(account["environment"], json!("demo"));
    assert_eq!(account["login"], json!("4292228"));
    assert!(account["expiresAt"].is_null(), "{body}");
    assert!(account["lastOk"].as_i64().is_some(), "{body}");
    assert!(!body.contains(ACCESS), "{body}");

    // The picker of 50.2 writes `login` alone; the pair is untouched.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({ "login": "4292229" })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["login"], json!("4292229"), "{body}");
    assert!(!body.contains(ACCESS), "{body}");
}

#[tokio::test]
async fn a_refreshed_pair_is_persisted_and_used_on_the_next_start() {
    // The stored token is already dead; the fake only accepts the fresh one.
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("test result");
    assert_eq!(result["ok"], json!(true), "{body}");
    // App auth → refused list → refresh → list → account auth.
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);
    assert_eq!(fake.tokens(), [ACCESS, FRESH_ACCESS]);

    // The new pair is in the encrypted store, with the expiry from `expiresIn`.
    let (secret_id,): (Option<String>,) =
        sqlx::query_as("SELECT secret_id FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(&secret_id.expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(stored.contains(FRESH_REFRESH), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");
    assert!(stored.contains("expires_at"), "{stored}");

    // The next start uses the stored pair: no second refresh.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("result")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(
        fake.frames(),
        [2100, 2149, 2173, 2149, 2102, 2100, 2149, 2102],
        "the second run starts with the stored pair and refreshes nothing"
    );
    assert_eq!(fake.tokens(), [ACCESS, FRESH_ACCESS, FRESH_ACCESS]);
}

#[tokio::test]
async fn no_response_log_or_audit_line_contains_a_secret_or_a_token() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .try_init();

    let (_fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (_, created) = create(&state, &token, credential(ACCESS)).await;
    let id = created["id"].as_str().expect("id").to_owned();

    let mut bodies = vec![created.to_string()];
    for (method, uri, body) in [
        (Method::GET, "/api/accounts".to_owned(), None),
        (Method::GET, format!("/api/accounts/{id}"), None),
        (Method::POST, format!("/api/accounts/{id}/test"), None),
        (
            Method::PATCH,
            format!("/api/accounts/{id}"),
            Some(json!({ "label": "Renamed" })),
        ),
    ] {
        bodies.push(text(call(&state, request(method, &uri, body, Some(&token))).await).await);
    }
    // A second test runs the refresh inside the saved pair.
    bodies.push(
        text(
            call(
                &state,
                request(
                    Method::POST,
                    &format!("/api/accounts/{id}/test"),
                    None,
                    Some(&token),
                ),
            )
            .await,
        )
        .await,
    );

    let audit: Vec<(String, String)> = sqlx::query_as("SELECT action, detail_json FROM audit")
        .fetch_all(&state.pool)
        .await
        .expect("audit");
    let audit_text: String = audit
        .into_iter()
        .map(|(action, detail)| format!("{action} {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(audit_text.contains("account.create"), "{audit_text}");

    for (what, haystack) in [
        ("a response", bodies.join("\n")),
        ("the log", logs.text()),
        ("an audit row", audit_text),
    ] {
        for secret in [ACCESS, REFRESH, CLIENT_SECRET, FRESH_ACCESS, FRESH_REFRESH] {
            assert!(
                !haystack.contains(secret),
                "{what} carries the credential: {haystack}"
            );
        }
    }
}

#[tokio::test]
async fn the_environment_seeds_only_without_a_ctrader_row() {
    let (state, _store) = state().await;
    let env = |key: &str| match key {
        "OCD_CTRADER_CLIENT_ID" => Some("app-1".to_owned()),
        "OCD_CTRADER_SECRET" => Some(CLIENT_SECRET.to_owned()),
        "OCD_CTRADER_ACCESS_TOKEN" => Some(ACCESS.to_owned()),
        "OCD_CTRADER_ENV" => Some("demo".to_owned()),
        _ => None,
    };

    // No row: the environment is the seed the 31.x feed would use.
    let seeded = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(seeded.len(), 1);
    assert_eq!(seeded[0].tokens.access_token, ACCESS);

    // One enabled row: the environment is ignored.
    let token = login(&state).await;
    let (status, _) = create(&state, &token, credential("row-access")).await;
    assert_eq!(status, StatusCode::OK);
    let stored = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].tokens.access_token, "row-access");

    // No account left: the seed returns.
    sqlx::query("DELETE FROM accounts")
        .execute(&state.pool)
        .await
        .expect("delete");
    let fallback = accounts::ctrader_credentials(&state, env).await;
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0].tokens.access_token, ACCESS);
}

// ── 31.2: the client itself, a source row and the captured fixtures ──────

async fn create_source(state: &AppState, token: &str, mut fields: Value) -> (StatusCode, Value) {
    // The registry keeps the environment in the row, not among the fields.
    fields
        .as_object_mut()
        .expect("object")
        .remove("environment");
    let response = call(
        state,
        request(
            Method::POST,
            "/api/sources",
            Some(json!({
                "kind": "ctrader",
                "label": "Pepperstone demo",
                "environment": "demo",
                "fields": fields
            })),
            Some(token),
        ),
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
async fn the_connection_heartbeats_and_the_source_test_lists_the_accounts() {
    // The stored access token is stale: the source test has to refresh, store
    // the fresh pair in the source's secret, and list the accounts.
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["hasSecret"], json!(true));
    assert!(!created.to_string().contains(CLIENT_SECRET), "{created}");

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("probe");
    assert_eq!(result["ok"], json!(true), "{body}");
    assert!(
        result["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("2 accounts"),
        "{body}"
    );
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);

    // The fresh pair lives in the row's encrypted secret, with the fields the
    // form wrote untouched.
    let (secret_id,): (Option<String>,) =
        sqlx::query_as("SELECT secret_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(&secret_id.clone().expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(stored.contains(FRESH_REFRESH), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");
    assert!(stored.contains("app-1"), "{stored}");

    // A second test keeps the pair it stored: no refresh again.
    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("probe")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(
        fake.frames(),
        [2100, 2149, 2173, 2149, 2102, 2100, 2149, 2102],
        "the second test reuses the stored pair"
    );
}

#[tokio::test]
async fn a_dead_refresh_token_marks_the_source_reauthorize_and_stops() {
    let (fake, url) = Fake::start_refusing_refresh(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    // The stored token is stale, so the list is refused and the refresh runs.
    let (status, created) = create_source(&state, &token, credential("tok-STALE")).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/sources/{id}/test"),
            None,
            Some(&token),
        ),
    )
    .await;
    let body = text(response).await;
    let result: Value = serde_json::from_str(&body).expect("probe");
    assert_eq!(result["ok"], json!(false), "{body}");
    assert!(
        result["error"]
            .as_str()
            .unwrap_or_default()
            .contains("re-authorize"),
        "{body}"
    );

    // One attempt, no retry storm, and the row says what to do.
    assert_eq!(fake.frames(), [2100, 2149, 2173]);
    let (status,): (String,) = sqlx::query_as("SELECT status FROM sources WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("row");
    assert_eq!(status, "ctrader token expired, re-authorize");
}

#[tokio::test]
async fn the_client_sends_a_heartbeat_on_the_wire() {
    let (fake, url) = Fake::start(ACCESS).await;
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    let mut session = ocd::ctrader::authorize(&url, &credentials, None)
        .await
        .expect("handshake");
    assert_eq!(session.account.trader_login, 4292228);
    session.heartbeat().await.expect("heartbeat");
    session.heartbeat().await.expect("heartbeat");
    // The fake answers on its own task: give it a moment to record the frames.
    for _ in 0..50 {
        if fake.frames().len() == 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(fake.frames(), [2100, 2149, 2102, 51, 51]);
}

#[test]
fn the_captured_fixtures_parse() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ctrader");
    let read = |name: &str| -> String {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|error| panic!("fixtures/ctrader/{name}: {error}"))
    };

    // The token-bearing messages are never kept: no fixture may carry one.
    for name in [
        "app-auth-res.json",
        "account-list-res.json",
        "account-auth-res.json",
        "error-res.json",
    ] {
        let text = read(name);
        for key in ["accessToken", "refreshToken", "clientSecret"] {
            assert!(!text.contains(key), "fixtures/ctrader/{name} carries {key}");
        }
    }

    let app: Value = serde_json::from_str(&read("app-auth-res.json")).expect("app auth");
    assert!(app.is_object(), "{app}");

    let list: Value = serde_json::from_str(&read("account-list-res.json")).expect("account list");
    let accounts: Vec<ocd::ctrader::TraderAccount> =
        serde_json::from_value(list["ctidTraderAccount"].clone()).expect("accounts");
    assert!(!accounts.is_empty(), "{list}");
    assert!(accounts
        .iter()
        .all(|account| account.ctid_trader_account_id > 0));
    // The feed reads a demo account, so at least one must be demo.
    assert!(
        accounts.iter().any(|account| !account.is_live),
        "{accounts:?}"
    );
    assert!(accounts
        .iter()
        .all(|account| !account.broker_title_short.is_empty()));

    let auth: Value = serde_json::from_str(&read("account-auth-res.json")).expect("account auth");
    assert!(auth.is_object(), "{auth}");

    let error: Value = serde_json::from_str(&read("error-res.json")).expect("error");
    let code = error["errorCode"].as_str().expect("errorCode");
    assert_eq!(code, "CH_ACCESS_TOKEN_INVALID", "{error}");
    assert!(!error["description"].as_str().unwrap_or_default().is_empty());
}

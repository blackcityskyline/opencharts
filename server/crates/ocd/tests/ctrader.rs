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
    /// `2147` right after the spot subscription: the account session died
    /// under the live feed.
    invalidate_on_subscribe: Arc<Mutex<bool>>,
    /// The last `2137` payload: the window and the count the client asked for.
    trendbars: Arc<Mutex<Option<Value>>>,
    /// Every `2127`/`2129` payload, in order: what the feed subscribed and
    /// unsubscribed (50.9).
    spots: Arc<Mutex<Vec<(u16, Value)>>>,
}

impl Fake {
    fn new(accept: &str) -> Self {
        Self {
            frames: Arc::default(),
            tokens: Arc::default(),
            accept: accept.to_owned(),
            refuse_refresh: false,
            invalidate_on_subscribe: Arc::default(),
            trendbars: Arc::default(),
            spots: Arc::default(),
        }
    }

    /// 31.4: the venue invalidates the account session mid-stream.
    fn invalidate_on_subscribe(&self) {
        *self.invalidate_on_subscribe.lock().expect("flag") = true;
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

    fn spot_frames(&self) -> Vec<(u16, Value)> {
        self.spots.lock().expect("spots").clone()
    }

    fn trendbar_request(&self) -> Value {
        self.trendbars
            .lock()
            .expect("request")
            .clone()
            .expect("no 2137 request")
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
                                    "traderLogin": 1001,
                                    "brokerTitleShort": "Pepperstone"
                                },
                                {
                                    "ctidTraderAccountId": 4343,
                                    "isLive": true,
                                    "traderLogin": 1002,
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
            2137 => {
                *fake.trendbars.lock().expect("request") = Some(payload.clone());
                (
                    2138,
                    json!({
                        "ctidTraderAccountId": 4242,
                        "period": 9,
                        "symbolId": 1,
                        "hasMore": false,
                        "trendbar": [
                            {
                                "volume": 42,
                                "low": 109875433,
                                "deltaOpen": 100,
                                "deltaClose": 200,
                                "deltaHigh": 300,
                                "utcTimestampInMinutes": 29000000
                            },
                            {
                                "volume": 7,
                                "low": 109900000,
                                "deltaOpen": 0,
                                "deltaClose": 500,
                                "deltaHigh": 900,
                                "utcTimestampInMinutes": 29000060
                            }
                        ]
                    }),
                )
            }
            2114 => (
                2115,
                json!({
                    "symbol": [
                        {
                            "symbolId": 1,
                            "symbolName": "EUR/USD",
                            "enabled": true,
                            "description": "Euro vs US Dollar"
                        },
                        {
                            "symbolId": 2,
                            "symbolName": "XAU/USD",
                            "enabled": true,
                            "description": "Gold vs US Dollar"
                        },
                        {
                            "symbolId": 3,
                            "symbolName": "OLD/USD",
                            "enabled": false
                        }
                    ]
                }),
            ),
            2116 => (
                2117,
                json!({
                    "symbol": [
                        { "symbolId": 1, "digits": 5, "pipPosition": 4, "lotSize": 10000000 },
                        { "symbolId": 2, "digits": 2, "pipPosition": 1, "lotSize": 100 }
                    ]
                }),
            ),
            2102 => (2103, json!({})),
            2127 => {
                fake.spots
                    .lock()
                    .expect("spots")
                    .push((2127, payload.clone()));
                (2128, json!({ "subscribedSymbolId": payload["symbolId"] }))
            }
            2129 => {
                fake.spots
                    .lock()
                    .expect("spots")
                    .push((2129, payload.clone()));
                (2130, json!({}))
            }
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
        if kind != 2127 {
            continue;
        }
        // 31.4: the live feed. A bid-only delta, then an ask that completes
        // the quote, then a trendbar-only event that is not a quote.
        let mut events = vec![
            json!({ "symbolId": 1, "bid": 109875, "timestamp": 1_700_000_000_000_i64 }),
            json!({ "symbolId": 1, "ask": 109900, "timestamp": 1_700_000_001_000_i64 }),
        ];
        if *fake.invalidate_on_subscribe.lock().expect("flag") {
            events = vec![];
            let frame = json!({
                "payloadType": 2147,
                "payload": { "ctidTraderAccountId": 4242 }
            });
            if socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
        for payload in events {
            let frame = json!({ "payloadType": 2131, "payload": payload });
            if socket
                .send(Message::Text(frame.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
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
    assert_eq!(accounts[0]["traderLogin"], json!(1001));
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
    assert_eq!(account["login"], json!("1001"));
    assert!(account["expiresAt"].is_null(), "{body}");
    assert!(account["lastOk"].as_i64().is_some(), "{body}");
    assert!(!body.contains(ACCESS), "{body}");

    // The picker of 50.2 writes `login` alone; the pair is untouched.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({ "login": "1002" })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    let account: Value = serde_json::from_str(&body).expect("account");
    assert_eq!(account["login"], json!("1002"), "{body}");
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
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM accounts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, &secret_id.expect("secret"))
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
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, &secret_id.clone().expect("secret"))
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
    let mut session = ocd::ctrader::authorize(&url, &credentials, None, &ocd::net::Route::direct())
        .await
        .expect("handshake");
    assert_eq!(session.account.trader_login, 1001);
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

// ── 31.3: symbols and candles ────────────────────────────────────────────

async fn session(url: &str) -> ocd::ctrader::Session {
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    ocd::ctrader::authorize(url, &credentials, None, &ocd::net::Route::direct())
        .await
        .expect("handshake")
}

#[tokio::test]
async fn symbols_and_candles_come_from_the_fake_venue() {
    let (fake, url) = Fake::start(ACCESS).await;
    let mut session = session(&url).await;

    let symbols = session.load_symbols().await.expect("symbols");
    let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(names, ["EUR/USD", "XAU/USD"], "the disabled one is dropped");
    let eurusd = session.symbol("EURUSD").expect("EURUSD");
    assert_eq!(eurusd.digits, 5);
    assert_eq!(eurusd.symbol_id, 1);
    assert_eq!(
        session
            .symbol("eurusd")
            .expect("case-insensitive")
            .symbol_id,
        1
    );

    // One page, trimmed to [from, to) and scaled from the low.
    let candles = session
        .trendbars(eurusd.symbol_id, eurusd.digits, "H1", 0, i64::MAX / 2, 100)
        .await
        .expect("trendbars");
    assert_eq!(candles.len(), 2, "{candles:?}");
    assert_eq!(candles[0].time, 29000000 * 60);
    assert_eq!(candles[0].low, 1098.75433);
    assert_eq!(candles[0].open, 1098.75533);
    assert_eq!(candles[0].close, 1098.75633);
    assert_eq!(candles[0].high, 1098.75733);
    assert_eq!(candles[0].volume, 42);
    assert_eq!(candles[1].close, 1099.005);
    assert_eq!(fake.frames(), [2100, 2149, 2102, 2114, 2116, 2137]);

    // An unknown timeframe is refused before any request leaves.
    assert!(ocd::ctrader::period("3h").is_none());
    assert!(ocd::ctrader::period("1h").is_some());
    // A `limit`-only request asks for that many bars: 100 H1 is 100 hours,
    // not the 24 that used to give 23 bars (31.5).
    assert_eq!(ocd::ctrader::timeframe_minutes("1h"), Some(60));
    assert_eq!(ocd::ctrader::timeframe_minutes("1m"), Some(1));
    assert_eq!(ocd::ctrader::timeframe_minutes("1d"), Some(1440));
    assert_eq!(ocd::ctrader::timeframe_minutes("3h"), None);
}

#[test]
fn the_captured_symbols_and_trendbars_scale_into_candles() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ctrader");
    let read = |name: &str| -> String {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|error| panic!("fixtures/ctrader/{name}: {error}"))
    };
    let light: Value = serde_json::from_str(&read("symbols-res.json")).expect("2115");
    let full: Value = serde_json::from_str(&read("symbols-by-id-res.json")).expect("2117");
    let symbols = ocd::ctrader::parse_symbols(&light, &full);
    assert!(!symbols.is_empty(), "no symbol in the fixture");
    let eurusd = symbols
        .iter()
        .find(|symbol| symbol.native() == "EURUSD")
        .expect("EURUSD in the demo symbol list");
    assert_eq!(eurusd.digits, 5, "{eurusd:?}");

    // The terminal's shape: `ctrader:EURUSD`, tick size from digits.
    let mapped = ocd::ctrader::symbols_of(&symbols);
    let eurusd_symbol = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:EURUSD")
        .expect("EURUSD in the list");
    assert_eq!(eurusd_symbol.name, "EURUSD");
    assert_eq!(eurusd_symbol.tick_size, 0.00001);
    assert_eq!(eurusd_symbol.source, "ctrader");
    assert_eq!(eurusd_symbol.market, "fx");
    assert_eq!(eurusd_symbol.category, "FOREX");
    assert_eq!(eurusd_symbol.contract_size, 100_000.0);
    let gold = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:XAUUSD")
        .expect("XAUUSD in the list");
    assert_eq!(gold.category, "METALS", "{gold:?}");
    assert_eq!(gold.tick_size, 0.01);
    let index = mapped
        .iter()
        .find(|symbol| symbol.id == "ctrader:US500")
        .expect("US500 in the list");
    assert_eq!(index.category, "INDICES", "{index:?}");
    assert_eq!(index.tick_size, 0.1);
    assert_eq!(ocd::ctrader::tick_size(2), 0.01);
    assert_eq!(ocd::ctrader::tick_size(5), 0.00001);
    let venue = ocd::source::VenueSymbol::parse("ctrader:EURUSD").expect("grammar");
    assert_eq!(venue.source, ocd::source::SourceId::Ctrader);
    assert_eq!(venue.symbol, "EURUSD");
    assert_eq!(venue.format(), "ctrader:EURUSD");

    let bars: Value = serde_json::from_str(&read("trendbars-res.json")).expect("2138");
    let list: Vec<ocd::ctrader::Trendbar> =
        serde_json::from_value(bars["trendbar"].clone()).expect("trendbar");
    assert!(!list.is_empty(), "no trendbar in the fixture");
    for bar in &list {
        let candle = bar.to_candle(eurusd.digits);
        assert!(candle.low > 0.0, "{candle:?}");
        assert!(candle.open >= candle.low, "{candle:?}");
        assert!(candle.high >= candle.high.min(candle.open), "{candle:?}");
        assert!(candle.close >= candle.low, "{candle:?}");
        assert!(candle.high >= candle.open.max(candle.close), "{candle:?}");
        // Rounded to the symbol's digits, so 31.5 can compare with OANDA.
        let scaled = candle.close * 10_f64.powi(eurusd.digits as i32);
        assert!((scaled - scaled.round()).abs() < 1e-6, "{candle:?}");
        assert_eq!(candle.time % 60, 0);
        assert!(candle.volume >= 0);
    }
}

// ── 31.4: live spots ─────────────────────────────────────────────────────

#[test]
fn spot_deltas_merge_into_a_quote_only_when_both_sides_are_known() {
    let mut merger = ocd::ctrader::SpotMerger::default();
    // One side alone cannot make a tick yet.
    assert_eq!(
        merger.merge(&json!({
            "symbolId": 1,
            "bid": 109875,
            "timestamp": 1_700_000_000_000_i64
        })),
        None
    );
    assert_eq!(
        merger.merge(&json!({
            "symbolId": 1,
            "ask": 109900,
            "timestamp": 1_700_000_001_000_i64
        })),
        Some((1, 1.09875, 1.099, 1_700_000_001))
    );
    // A later bid-only delta keeps the last ask, and its own timestamp is not
    // in the event: the previous one stands.
    assert_eq!(
        merger.merge(&json!({ "symbolId": 1, "bid": 109880 })),
        Some((1, 1.0988, 1.099, 1_700_000_001))
    );
    // A trendbar-only event is not a quote, and an unknown symbol has none.
    assert_eq!(
        merger.merge(&json!({ "symbolId": 1, "trendbar": [{ "volume": 2 }] })),
        Some((1, 1.0988, 1.099, 1_700_000_001))
    );
    assert_eq!(merger.merge(&json!({ "symbolId": 9, "bid": 1 })), None);
}

/// Poll a condition for up to five seconds, then report it: the feed tasks are
/// spawned, so a frame appears "soon", never synchronously.
async fn until(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..200 {
        if check() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    check()
}

async fn ctrader_source(url: &str) -> ocd::ctrader::CtraderSource {
    let fields = credential(ACCESS);
    let credentials = ocd::ctrader::Credentials::from_fields(fields.as_object().expect("object"))
        .expect("parses");
    ocd::ctrader::CtraderSource::new(credentials, url)
}

#[tokio::test]
async fn the_live_spot_stream_answers_ticks_with_the_terminal_id() {
    use ocd::{pricing::PriceSource, source::MarketSource};

    let (fake, url) = Fake::start(ACCESS).await;
    let source = ctrader_source(&url).await;
    let mut feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    assert!(
        fake.frames().contains(&2127),
        "no spot subscription: {:?}",
        fake.frames()
    );

    let line = tokio::time::timeout(std::time::Duration::from_secs(5), feed.recv())
        .await
        .expect("a tick")
        .expect("a line")
        .expect("no error");
    let tick = source.parse(&line).expect("a tick");
    assert_eq!(tick.instrument, "ctrader:EURUSD");
    assert_eq!(tick.bid, 1.09875);
    assert_eq!(tick.ask, 1.099);
    assert_eq!(tick.ts, 1_700_000_001);
}

#[tokio::test]
async fn a_dead_token_is_a_fatal_stream_error_the_supervisor_stops_on() {
    use ocd::pricing::PriceSource;

    let source = ctrader_source("ws://127.0.0.1:9").await;
    assert_eq!(
        source.fatal("ctrader token expired, re-authorize (CH_ACCESS_TOKEN_INVALID)"),
        Some("ctrader token expired, re-authorize")
    );
    // Anything else is a reconnect, not a dead credential.
    assert_eq!(source.fatal("cTrader socket: Connection reset"), None);
    // The instrument refresh reads the same marker, so the two tasks agree.
    assert_eq!(
        ocd::sources::fatal_status("ctrader token expired, re-authorize (x)"),
        Some("ctrader token expired, re-authorize")
    );
    assert_eq!(ocd::sources::fatal_status("cTrader socket: reset"), None);
}

#[tokio::test]
async fn an_invalidated_account_session_is_a_reconnect_not_a_dead_token() {
    use ocd::pricing::PriceSource;
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start(ACCESS).await;
    fake.invalidate_on_subscribe();
    let source = ctrader_source(&url).await;
    let mut feed = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect("stream");
    // The invalidation rides the live feed, so it arrives as a line, not as a
    // connect failure. The supervisor reconnects, and `authorize` refreshes
    // there; only a refused refresh is fatal.
    let line = tokio::time::timeout(std::time::Duration::from_secs(5), feed.recv())
        .await
        .expect("an event")
        .expect("a line");
    let error = line.expect_err("an error");
    assert!(error.contains("2147"), "{error}");
    assert_eq!(source.fatal(&error), None, "{error}");
}

#[tokio::test]
async fn a_refused_refresh_stops_the_feed_with_the_reauth_status() {
    use ocd::pricing::PriceSource;
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start_refusing_refresh("tok-OTHER").await;
    let source = ctrader_source(&url).await;
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        source.stream(vec!["EURUSD".to_owned()]),
    )
    .await
    .expect("connect")
    .expect_err("the refresh is refused");
    assert!(error.contains("re-authorize"), "{error}");
    // Which is what the supervisor stores on the row and stops for.
    assert_eq!(
        source.fatal(&error),
        Some("ctrader token expired, re-authorize")
    );
    // One handshake, one refused refresh: no retry storm inside the client.
    assert_eq!(fake.frames(), [2100, 2149, 2173]);
}

#[tokio::test]
async fn a_limit_only_candle_request_asks_for_that_many_bars() {
    use ocd::source::MarketSource;

    let (fake, url) = Fake::start(ACCESS).await;
    let source = ctrader_source(&url).await;
    let to_ms = 1_742_000_000_000;
    let candles = source
        .candles(ocd::oanda::CandleRequest {
            instrument: "EURUSD".to_owned(),
            timeframe: "1h".to_owned(),
            limit: Some(100),
            from_ms: None,
            to_ms: Some(to_ms),
        })
        .await
        .expect("candles");
    assert!(candles.len() <= 2, "{candles:?}");
    let request = fake.trendbar_request();
    assert_eq!(request["period"], json!("H1"));
    assert_eq!(request["count"], json!(100));
    let from = request["fromTimestamp"].as_i64().expect("from");
    assert_eq!(to_ms - from, 100 * 60 * 60_000, "100 H1 bars of history");
}

/// 31.4/50.4: the pair written by a refresh must survive a process restart,
/// not just a second request in the same process. A new `AppState` and a new
/// secret store read the same database, and the feed starts with the stored
/// pair: no second `2173` on the wire.
#[tokio::test]
async fn a_restart_after_the_refresh_starts_the_feed_with_the_stored_pair() {
    let (fake, url) = Fake::start(FRESH_ACCESS).await;
    let (state, store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    // The row holds a dead token, so its first test refreshes and stores.
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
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
    assert_eq!(response.status(), StatusCode::OK);
    let body = text(response).await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).expect("probe")["ok"],
        json!(true),
        "{body}"
    );
    assert_eq!(fake.frames(), [2100, 2149, 2173, 2149, 2102]);
    let (secret_id, user_id): (Option<String>, Option<i64>) =
        sqlx::query_as("SELECT secret_id, user_id FROM sources WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let stored = store
        .get(user_id, secret_id.as_deref().expect("secret"))
        .await
        .expect("get")
        .expect("stored");
    assert!(stored.contains(FRESH_ACCESS), "{stored}");
    assert!(!stored.contains(ACCESS), "{stored}");

    // "Restart": a new state and a new store over the same database, as
    // `main` builds them from the same master key file.
    let restarted = AppState::new(state.pool.clone(), "secret").with_secrets(Some(Arc::new(
        SecretStore::for_tests([9_u8; 32], state.pool.clone()),
    )));
    restarted.set_ctrader_url(&url);
    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    let installed = feeds.poll(&restarted, &config).await;
    assert_eq!(installed, [ocd::source::SourceId::Ctrader], "{installed:?}");
    for _ in 0..100 {
        if fake.frames().contains(&2116) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let frames = fake.frames();
    // Index 0..5 is the first process (including its one refresh); the
    // restarted feed starts at 5 and must go straight to the account list.
    assert!(
        !frames[5..].contains(&2173),
        "the restarted feed refreshed a pair it already stored: {frames:?}"
    );
    assert_eq!(&frames[5..10], [2100, 2149, 2102, 2114, 2116], "{frames:?}");
    assert_eq!(fake.tokens().last().map(String::as_str), Some(FRESH_ACCESS));
}

#[tokio::test]
async fn the_registry_row_installs_one_ctrader_feed() {
    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");

    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    let installed = feeds.poll(&state, &config).await;
    assert_eq!(installed, [ocd::source::SourceId::Ctrader], "{installed:?}");
    // One instrument refresh and one supervisor.
    assert_eq!(feeds.running(), 2);

    // The list lands in the background: the row's feed authorized and asked
    // for the symbols, so a tab can resolve `ctrader:EURUSD` next.
    for _ in 0..100 {
        if fake.frames().contains(&2116) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(fake.frames().first(), Some(&2100), "{:?}", fake.frames());
    assert!(fake.frames().contains(&2116), "{:?}", fake.frames());
    assert_eq!(
        state.interest().instrument("ctrader:EURUSD").as_deref(),
        Some("EURUSD")
    );

    // 31.4: a spot event on the wire reaches the tick bus under the terminal
    // id, which is what alerts and the `/ws` fan-out read.
    assert_eq!(
        ocd::ctrader::default_watchlist(),
        [
            "ctrader:EURUSD",
            "ctrader:GBPUSD",
            "ctrader:USDJPY",
            "ctrader:XAUUSD",
            "ctrader:US500"
        ]
    );
    assert_eq!(
        state.interest().all_for(ocd::source::SourceId::Ctrader),
        ["EURUSD", "XAUUSD"],
        "the default list, cut to what the venue lists"
    );
    let tick = state.ticks().watch("ctrader:EURUSD");
    let mut seen = None;
    for _ in 0..200 {
        seen = tick.borrow().clone();
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let tick = seen.unwrap_or_else(|| panic!("no ctrader tick on the bus: {:?}", fake.frames()));
    assert_eq!(tick.bid, 1.09875);
    assert_eq!(tick.ask, 1.099);
}

/// 50.9: a row with its own symbol list streams exactly that list, and a later
/// change reaches the running feed as `2127`/`2129` deltas — the socket, the
/// handshake and the symbol list fetched at connect stay as they were.
#[tokio::test]
async fn a_changed_symbol_list_resubscribes_without_a_new_handshake() {
    use ocd::source::SourceId;

    let (fake, url) = Fake::start(ACCESS).await;
    let (state, _store) = state().await;
    state.set_ctrader_url(&url);
    let token = login(&state).await;
    let (status, created) = create_source(&state, &token, credential(ACCESS)).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();

    // The row starts empty (the venue's defaults); pin it before the first
    // poll, while the venue's list is not cached yet.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:EURUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let pinned: Value = serde_json::from_str(&text(response).await).expect("row");
    assert_eq!(pinned["symbols"], json!(["ctrader:EURUSD"]));

    let config = ocd::config::Config::from_lookup(|key| {
        (key == "OCD_PASSWORD").then(|| "secret".to_owned())
    })
    .expect("config");
    let mut feeds = ocd::wiring::Feeds::new();
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2127 && body["symbolId"] == json!([1])))
        .await,
        "no EURUSD subscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );
    // The instrument refresh opens its own connection, so "no reconnect"
    // means these counts do not move from now on.
    let count = |kind: u16| fake.frames().iter().filter(|frame| **frame == kind).count();
    let handshakes = count(2100);
    let lists = count(2114);

    // Add XAUUSD: a 2127 for it, on the same socket.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:EURUSD", "ctrader:XAUUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2127 && body["symbolId"] == json!([2])))
        .await,
        "no XAUUSD subscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );

    // Drop EURUSD: a 2129 for it. Still one handshake, one symbol list.
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/sources/{id}"),
            Some(json!({ "symbols": ["ctrader:XAUUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    feeds.poll(&state, &config).await;
    assert!(
        until(|| fake
            .spot_frames()
            .iter()
            .any(|(kind, body)| *kind == 2129 && body["symbolId"] == json!([1])))
        .await,
        "no EURUSD unsubscription: {:?} {:?}",
        fake.frames(),
        fake.spot_frames()
    );

    assert_eq!(
        count(2100),
        handshakes,
        "the feed reconnected: {:?}",
        fake.frames()
    );
    assert_eq!(
        count(2114),
        lists,
        "the symbol list was fetched again: {:?}",
        fake.frames()
    );
    assert_eq!(
        state.interest().all_for(SourceId::Ctrader),
        ["XAUUSD"],
        "the base set follows the row"
    );
}

/// 69.11 (2): the price feed is one per box, so it belongs to the owner.
/// Another user's cTrader account must not become the shared feed's source.
#[tokio::test]
async fn a_second_users_ctrader_account_does_not_feed_the_box() {
    let (state, _store) = state().await;
    let owner_token = login(&state).await;
    let (status, body) = create(&state, &owner_token, credential("row-access")).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let second = ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    sqlx::query("UPDATE accounts SET user_id = ? WHERE platform = 'ctrader'")
        .bind(second)
        .execute(&state.pool)
        .await
        .expect("reassign");

    // The owner has no cTrader account any more, and the environment is not
    // configured here: the feed has nothing rather than the other user's pair.
    let env = |_: &str| None;
    let found = accounts::ctrader_credentials(&state, env).await;
    assert!(
        found.is_empty(),
        "the shared feed took a second user's credentials: {}",
        found.len()
    );
}

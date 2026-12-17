//! 50.3 — cTrader OAuth, against a fake token endpoint.
//!
//! The redirect URI is `<origin>/api/oauth/ctrader/callback`, the state is
//! single-use and ten minutes old at most, and the code exchange stores the
//! pair without letting it into a response, a log line or an audit row.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, State as AxumState},
    http::{header, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use ocd::{app, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const CLIENT_SECRET: &str = "cli-OAUTH-SECRET-55aa";
const OLD_ACCESS: &str = "old-access-token";
const NEW_ACCESS: &str = "oauth-access-SECRET-1102";
const NEW_REFRESH: &str = "oauth-refresh-SECRET-2203";
const CODE: &str = "the-code";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64
}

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
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "ocd.test")
        .header("x-forwarded-proto", "https");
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
    let store = Arc::new(SecretStore::for_tests([3_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store.clone()));
    (state, store)
}

/// A token endpoint: records each query string (the fake's own memory, never a
/// log) and answers with `reply`.
#[derive(Clone)]
struct FakeToken {
    queries: Arc<Mutex<Vec<String>>>,
    reply: Value,
}

impl FakeToken {
    async fn start(reply: Value) -> (Self, String) {
        let fake = FakeToken {
            queries: Arc::default(),
            reply,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let served = Router::new()
            .route("/apps/token", get(token))
            .with_state(fake.clone());
        tokio::spawn(async move {
            axum::serve(listener, served).await.expect("serve");
        });
        (fake, format!("http://{address}/apps/token"))
    }

    fn queries(&self) -> Vec<String> {
        self.queries.lock().expect("queries").clone()
    }
}

async fn token(AxumState(fake): AxumState<FakeToken>, uri: axum::http::Uri) -> Response {
    fake.queries
        .lock()
        .expect("queries")
        .push(uri.query().unwrap_or_default().to_owned());
    Json(fake.reply.clone()).into_response()
}

async fn account(state: &AppState, token: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Pepperstone",
                "platform": "ctrader",
                "mode": "demo",
                "credential": {
                    "client_id": "app-1",
                    "client_secret": CLIENT_SECRET,
                    "access_token": OLD_ACCESS,
                    "environment": "demo"
                }
            })),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let created: Value = serde_json::from_str(&body).expect("account");
    created["id"].as_str().expect("id").to_owned()
}

/// The `state` out of the authorisation URL.
fn state_of(url: &str) -> String {
    let query = url.split('?').nth(1).expect("query");
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("state=") {
            return value.to_owned();
        }
    }
    panic!("no state in {url}");
}

#[tokio::test]
async fn start_needs_a_session_and_names_the_redirect_uri() {
    let (state, _store) = state().await;
    let refused = call(
        &state,
        request(
            Method::GET,
            "/api/oauth/ctrader/start?account=anything",
            None,
            None,
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    let token = login(&state).await;
    let id = account(&state, &token).await;
    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/start?account={id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&text(response).await).expect("start");
    let url = body["url"].as_str().expect("url");
    assert!(
        url.starts_with("https://id.ctrader.com/my/settings/openapi/grantingaccess/?"),
        "{url}"
    );
    assert!(url.contains("client_id=app-1"), "{url}");
    assert!(url.contains("scope=accounts"), "{url}");
    assert!(url.contains("product=web"), "{url}");
    assert!(
        url.contains("redirect_uri=https%3A%2F%2Focd.test%2Fapi%2Foauth%2Fctrader%2Fcallback"),
        "{url}"
    );
    assert_eq!(
        body["redirectUri"],
        json!("https://ocd.test/api/oauth/ctrader/callback")
    );
    assert!(!url.contains(CLIENT_SECRET), "{url}");
}

#[tokio::test]
async fn a_wrong_expired_or_reused_state_is_refused() {
    let (state, _store) = state().await;
    state.set_ctrader_token_url("http://127.0.0.1:1/apps/token");
    let token = login(&state).await;
    let id = account(&state, &token).await;

    // Wrong: never started here.
    let wrong = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state=nope"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);

    // Expired: inserted ten minutes ago.
    let expired = state.oauth_states().insert(&id, now() - 1).expect("state");
    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state={expired}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // The callback without a session is refused before the state is even read.
    let anonymous = state
        .oauth_states()
        .insert(&id, now() + 600)
        .expect("state");
    let refused = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state={anonymous}"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_code_exchange_stores_the_pair_and_logs_nothing() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .try_init();

    let (fake, url) = FakeToken::start(json!({
        "payload": {
            "accessToken": NEW_ACCESS,
            "refreshToken": NEW_REFRESH,
            "expiresIn": 2628000
        }
    }))
    .await;
    let (state, store) = state().await;
    state.set_ctrader_token_url(&url);
    let token = login(&state).await;
    let id = account(&state, &token).await;

    let started = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/start?account={id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let started: Value = serde_json::from_str(&text(started).await).expect("start");
    let oauth_state = state_of(started["url"].as_str().expect("url"));

    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state={oauth_state}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("cTrader is connected"), "{body}");

    // The fake saw the exchange this repository's client makes.
    let queries = fake.queries();
    assert_eq!(queries.len(), 1);
    let query = &queries[0];
    assert!(query.contains("grant_type=authorization_code"), "{query}");
    assert!(query.contains("code=the-code"), "{query}");
    assert!(query.contains("client_id=app-1"), "{query}");
    assert!(
        query.contains("redirect_uri=https%3A%2F%2Focd.test%2Fapi%2Foauth%2Fctrader%2Fcallback"),
        "{query}"
    );

    // The pair is stored encrypted, with an expiry.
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
    assert!(stored.contains(NEW_ACCESS), "{stored}");
    assert!(stored.contains(NEW_REFRESH), "{stored}");
    assert!(stored.contains("expires_at"), "{stored}");
    // The old pair is gone.
    assert!(!stored.contains(OLD_ACCESS), "{stored}");

    // A state is one authorisation: replaying it is refused.
    let reused = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state={oauth_state}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(reused.status(), StatusCode::BAD_REQUEST);

    // Neither the response, nor a log line, nor the audit carries a secret.
    let audit: Vec<(String, String)> = sqlx::query_as("SELECT action, detail_json FROM audit")
        .fetch_all(&state.pool)
        .await
        .expect("audit");
    let audit_text: String = audit
        .into_iter()
        .map(|(action, detail)| format!("{action} {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    for (what, haystack) in [
        ("a response", body),
        ("the log", logs.text()),
        ("an audit row", audit_text),
    ] {
        for secret in [CLIENT_SECRET, NEW_ACCESS, NEW_REFRESH] {
            assert!(
                !haystack.contains(secret),
                "{what} carries {secret}: {haystack}"
            );
        }
    }
}

#[tokio::test]
async fn an_endpoint_error_is_a_refusal_not_a_500() {
    let (fake, url) = FakeToken::start(json!({
        "errorCode": "CH_INVALID_GRANT",
        "description": "the code was already used"
    }))
    .await;
    let (state, _store) = state().await;
    state.set_ctrader_token_url(&url);
    let token = login(&state).await;
    let id = account(&state, &token).await;

    let started = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/start?account={id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let started: Value = serde_json::from_str(&text(started).await).expect("start");
    let oauth_state = state_of(started["url"].as_str().expect("url"));

    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/oauth/ctrader/callback?code={CODE}&state={oauth_state}"),
            None,
            Some(&token),
        ),
    )
    .await;
    let status = response.status();
    let body = text(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("CH_INVALID_GRANT"), "{body}");
    assert!(!body.contains(CLIENT_SECRET), "{body}");
    assert_eq!(fake.queries().len(), 1);
}

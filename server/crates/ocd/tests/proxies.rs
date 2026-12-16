//! 66.1 — proxy profiles: a password that never leaves the store, a kind the
//! server names when it refuses one, and a test whose failure messages tell a
//! wrong password from a connection that is not there.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, proxies, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Option<Value>, session: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, format!("ocd_session={session}"));
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

fn anonymous(method: Method, uri: &str) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

/// Everything the process logs, so "no log line holds the password" is a
/// checked claim and not a reading of the code.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("logs")).into_owned()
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

/// One subscriber per test process; the tests run in parallel and every one
/// reads the same buffer.
fn logs() -> &'static Logs {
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

async fn state() -> AppState {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([11_u8; 32], pool.clone()));
    AppState::new(pool, "secret").with_secrets(Some(store))
}

async fn login(state: &AppState) -> String {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"password": "secret"}).to_string()))
        .expect("login");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    let response = call(state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

/// A fake HTTP CONNECT proxy. It answers one request per connection and does
/// not dial the target: a 200 is the proxy's own claim that a tunnel is up.
fn fake_http_proxy(login: Option<(&'static str, &'static str)>) -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address");
    let expected =
        login.map(|(user, server)| format!("Basic {}", proxies::basic_credentials(user, server)));
    tokio::spawn(async move {
        let listener = TcpListener::from_std(listener).expect("listener");
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let expected = expected.clone();
            tokio::spawn(async move {
                let mut seen = Vec::new();
                let mut chunk = [0_u8; 512];
                while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    seen.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&seen);
                let authorized = expected
                    .as_deref()
                    .is_none_or(|wanted| text.contains(wanted));
                let answer = if authorized {
                    "HTTP/1.1 200 Connection established\r\n\r\n"
                } else {
                    "HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n"
                };
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    address
}

/// A fake SOCKS5 proxy offering the username/password method when a login is
/// given, otherwise the no-auth method.
fn fake_socks_proxy(login: Option<(&'static str, &'static str)>) -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let listener = TcpListener::from_std(listener).expect("listener");
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let Ok([version, count]) = socket.read_array::<2>().await else {
                    return;
                };
                if version != 5 {
                    return;
                }
                let mut methods = vec![0_u8; usize::from(count)];
                if socket.read_exact(&mut methods).await.is_err() {
                    return;
                }
                let wanted = if login.is_some() { 0x02 } else { 0x00 };
                if !methods.contains(&wanted) {
                    let _ = socket.write_all(&[0x05, 0xff]).await;
                    return;
                }
                if socket.write_all(&[0x05, wanted]).await.is_err() {
                    return;
                }
                if wanted == 0x02 {
                    let Ok([_, name_length]) = socket.read_array::<2>().await else {
                        return;
                    };
                    let mut name = vec![0_u8; usize::from(name_length)];
                    if socket.read_exact(&mut name).await.is_err() {
                        return;
                    }
                    let Ok([password_length]) = socket.read_array::<1>().await else {
                        return;
                    };
                    let mut password = vec![0_u8; usize::from(password_length)];
                    if socket.read_exact(&mut password).await.is_err() {
                        return;
                    }
                    let (user, server) = login.expect("a login");
                    let accepted = name == user.as_bytes() && password == server.as_bytes();
                    let answer: &[u8] = if accepted {
                        &[0x01, 0x00]
                    } else {
                        &[0x01, 0x01]
                    };
                    if socket.write_all(answer).await.is_err() || !accepted {
                        return;
                    }
                }
                // The CONNECT request: version, command, reserved, then the
                // address and port. Only the command is checked.
                let Ok([version, command, _, address_type]) = socket.read_array::<4>().await else {
                    return;
                };
                if version != 5 || command != 1 {
                    return;
                }
                let bound = match address_type {
                    0x01 => 4,
                    0x04 => 16,
                    0x03 => {
                        let Ok([length]) = socket.read_array::<1>().await else {
                            return;
                        };
                        usize::from(length)
                    }
                    _ => return,
                };
                let mut skipped = vec![0_u8; bound + 2];
                if socket.read_exact(&mut skipped).await.is_err() {
                    return;
                }
                let _ = socket
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                    .await;
                let _ = socket.shutdown().await;
            });
        }
    });
    address
}

/// A port nobody listens on: bind, read the address, drop the listener.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    port
}

async fn create(state: &AppState, session: &str, payload: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(Method::POST, "/api/proxies", Some(payload), session),
    )
    .await;
    let status = response.status();
    (status, body(response).await)
}

async fn test_target(state: &AppState, session: &str, id: &str, host: &str) -> Value {
    let response = call(
        state,
        request(
            Method::POST,
            &format!("/api/proxies/{id}/test"),
            Some(json!({ "host": host })),
            session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await
}

#[tokio::test]
async fn an_unknown_kind_and_a_bad_port_are_refused_by_field() {
    let state = state().await;
    let session = login(&state).await;

    let (status, answer) = create(
        &state,
        &session,
        json!({ "name": "x", "kind": "ftp", "host": "127.0.0.1", "port": 1080 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let message = answer["error"]["message"].as_str().expect("error");
    assert!(message.contains("kind"), "{message}");
    assert!(message.contains("socks5h"), "{message}");

    let (status, answer) = create(
        &state,
        &session,
        json!({ "name": "x", "kind": "socks5", "host": "http://127.0.0.1", "port": 1080 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["error"]["message"]
        .as_str()
        .expect("error")
        .contains("host"));

    let (status, answer) = create(
        &state,
        &session,
        json!({ "name": "x", "kind": "socks5", "host": "127.0.0.1", "port": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["error"]["message"]
        .as_str()
        .expect("error")
        .contains("port"));

    // A password with no username would be stored and never sent.
    let (status, answer) = create(
        &state,
        &session,
        json!({
            "name": "x",
            "kind": "http",
            "host": "127.0.0.1",
            "port": 8080,
            "password": "alone",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer["error"]["message"]
        .as_str()
        .expect("error")
        .contains("username"));
}

#[tokio::test]
async fn the_password_never_leaves_the_store() {
    let state = state().await;
    let session = login(&state).await;
    let password = "pr0xy-passphrase-that-must-not-appear";

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "office",
            "kind": "http",
            "host": "198.51.100.2",
            "port": 8080,
            "username": "black",
            "password": password,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["hasPassword"], json!(true));
    let id = created["id"].as_str().expect("id").to_owned();

    let list = body(call(&state, request(Method::GET, "/api/proxies", None, &session)).await).await;
    assert!(list.to_string().contains(&id));

    let secret_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("secrets");
    assert_eq!(secret_count, 1);
    let (stored, user_id): (String, Option<i64>) =
        sqlx::query_as("SELECT password_ref, user_id FROM proxies WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    // The pointer is the secret id, and the store round-trips it.
    assert_ne!(stored, password);
    let round_trip = state
        .secrets()
        .expect("store")
        .get(user_id, &stored)
        .await
        .expect("secret");
    assert_eq!(round_trip.as_deref(), Some(password));

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/proxies/{id}"),
            Some(json!({ "username": "black" })),
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let patched = body(response).await;

    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/proxies/{id}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    // Every answer, the logs and the audit rows, together: the plaintext never
    // appears, and neither does its base64 form (what the wire would carry).
    let audit: String = sqlx::query_scalar(
        "SELECT group_concat(detail_json) FROM audit WHERE action LIKE 'proxy.%'",
    )
    .fetch_one(&state.pool)
    .await
    .expect("audit");
    let actions: String =
        sqlx::query_scalar("SELECT group_concat(action) FROM audit WHERE action LIKE 'proxy.%'")
            .fetch_one(&state.pool)
            .await
            .expect("actions");
    for expected in ["proxy.create", "proxy.update", "proxy.delete"] {
        assert!(actions.contains(expected), "{actions}");
    }
    let encoded = proxies::basic_credentials("black", password);
    let haystack = format!("{created}{list}{patched}{audit}{}", logs().text());
    assert!(!haystack.contains(password), "{haystack}");
    assert!(!haystack.contains(&encoded), "{haystack}");

    let secret_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("secrets");
    assert_eq!(secret_count, 0);
}

#[tokio::test]
async fn a_replaced_password_leaves_one_secret_and_an_empty_one_deletes_it() {
    let state = state().await;
    let session = login(&state).await;

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "rotating",
            "kind": "socks5h",
            "host": "198.51.100.2",
            "port": 1080,
            "username": "black",
            "password": "first",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["id"].as_str().expect("id").to_owned();

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/proxies/{id}"),
            Some(json!({ "password": "second" })),
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await["hasPassword"], json!(true));
    let secrets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("secrets");
    assert_eq!(
        secrets, 1,
        "the old secret row is removed with the replacement"
    );
    let (pointer, user_id): (String, Option<i64>) =
        sqlx::query_as("SELECT password_ref, user_id FROM proxies WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    let value = state
        .secrets()
        .expect("store")
        .get(user_id, &pointer)
        .await
        .expect("secret");
    assert_eq!(value.as_deref(), Some("second"));

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/proxies/{id}"),
            Some(json!({ "password": "" })),
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body(response).await["hasPassword"], json!(false));
    let secrets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("secrets");
    assert_eq!(secrets, 0);
}

#[tokio::test]
async fn no_session_cannot_list_or_touch_a_proxy() {
    let state = state().await;
    let response = call(&state, anonymous(Method::GET, "/api/proxies")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = call(&state, anonymous(Method::POST, "/api/proxies")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_refused_connection_reads_differently_from_a_wrong_password() {
    let state = state().await;
    let session = login(&state).await;
    let proxy = fake_http_proxy(Some(("black", "right")));

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "bad-password",
            "kind": "http",
            "host": proxy.ip().to_string(),
            "port": proxy.port(),
            "username": "black",
            "password": "wrong",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let wrong = test_target(
        &state,
        &session,
        created["id"].as_str().expect("id"),
        "example.com",
    )
    .await;
    assert_eq!(wrong["ok"], json!(false));
    assert_eq!(wrong["errorClass"], json!("auth"));
    assert!(wrong["ms"].is_u64());
    let wrong_message = wrong["error"].as_str().expect("error").to_owned();
    assert!(
        wrong_message.contains("username or password"),
        "{wrong_message}"
    );

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "good-password",
            "kind": "http",
            "host": proxy.ip().to_string(),
            "port": proxy.port(),
            "username": "black",
            "password": "right",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let good = test_target(
        &state,
        &session,
        created["id"].as_str().expect("id"),
        "example.com",
    )
    .await;
    assert_eq!(good["ok"], json!(true), "{good}");
    assert!(good["detail"]
        .as_str()
        .expect("detail")
        .contains("example.com"));
    assert!(good["ms"].as_u64().expect("ms") < 5_000);

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "nothing-there",
            "kind": "socks5",
            "host": "127.0.0.1",
            "port": closed_port(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let refused = test_target(
        &state,
        &session,
        created["id"].as_str().expect("id"),
        "example.com",
    )
    .await;
    assert_eq!(refused["ok"], json!(false));
    assert_eq!(refused["errorClass"], json!("connect"));
    let refused_message = refused["error"].as_str().expect("error").to_owned();
    assert_ne!(refused_message, wrong_message);
    assert!(
        refused_message.contains("cannot reach the proxy"),
        "{refused_message}"
    );

    // The Sources page reads the last test off the profile (66.4): the failed
    // one is remembered with its class, a passing one clears it.
    let listed =
        body(call(&state, request(Method::GET, "/api/proxies", None, &session)).await).await;
    let remembered = listed
        .as_array()
        .expect("list")
        .iter()
        .find(|row| row["id"] == created["id"])
        .expect("the tested profile");
    assert!(remembered["lastTestAt"].as_i64().expect("at") > 0);
    assert_eq!(remembered["lastTestError"], json!("connect"));
}

#[tokio::test]
async fn a_socks5_tunnel_asks_for_the_login_and_reports_a_bad_one() {
    let state = state().await;
    let session = login(&state).await;
    let proxy = fake_socks_proxy(Some(("black", "right")));

    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "socks",
            "kind": "socks5h",
            "host": proxy.ip().to_string(),
            "port": proxy.port(),
            "username": "black",
            "password": "wrong",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["id"].as_str().expect("id").to_owned();
    let wrong = test_target(&state, &session, &id, "example.com").await;
    assert_eq!(wrong["errorClass"], json!("auth"), "{wrong}");

    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/proxies/{id}"),
            Some(json!({ "password": "right" })),
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let right = test_target(&state, &session, &id, "example.com").await;
    assert_eq!(right["ok"], json!(true), "{right}");
    assert_eq!(right["errorClass"], Value::Null);

    // `socks5` resolves the name here and sends an address; the fake accepts
    // whatever ATYP it is given.
    let open = fake_socks_proxy(None);
    let (status, created) = create(
        &state,
        &session,
        json!({
            "name": "local-dns",
            "kind": "socks5",
            "host": open.ip().to_string(),
            "port": open.port(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let local = test_target(
        &state,
        &session,
        created["id"].as_str().expect("id"),
        "localhost",
    )
    .await;
    assert_eq!(local["ok"], json!(true), "{local}");
}

/// 66.5 — the example in `docs/PROXY.md` is the schema: it is parsed and
/// created on the same endpoint the owner uses, so a doc drift fails the suite.
#[tokio::test]
async fn the_docs_example_matches_the_schema() {
    let text = include_str!("../../../../docs/PROXY.md");
    // One example, so the test cannot silently validate the wrong fence.
    assert_eq!(text.matches("```json").count(), 1);
    let block = text
        .split("```json")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/PROXY.md has a json example");
    let payload: Value = serde_json::from_str(block.trim()).expect("the example parses as JSON");
    let state = state().await;
    let session = login(&state).await;
    let (status, created) = create(&state, &session, payload).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["name"], "box");
    assert_eq!(created["kind"], "socks5h");
    // The example's password went to the secret store, not the response.
    assert_eq!(created["hasPassword"], json!(true));
    assert!(!created.to_string().contains("change-me"));
}

/// Read exactly `N` bytes; the fake proxies use it for the SOCKS fields.
trait ReadArray {
    async fn read_array<const N: usize>(&mut self) -> std::io::Result<[u8; N]>;
}

impl ReadArray for tokio::net::TcpStream {
    async fn read_array<const N: usize>(&mut self) -> std::io::Result<[u8; N]> {
        let mut buffer = [0_u8; N];
        self.read_exact(&mut buffer).await?;
        Ok(buffer)
    }
}

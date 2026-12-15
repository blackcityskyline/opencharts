//! 66.2 — the factory: a source's calls leave through its proxy and no other
//! way, `direct` ignores the global default, and the wiring hands the route to
//! the venue it builds.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use ocd::{db, net, secrets::SecretStore, wiring, AppState};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A forward HTTP proxy: it records the absolute URL it was asked for, answers
/// with a fixed body and **never dials the target**. A captured line is the
/// proof that the call went through it.
#[derive(Default)]
struct Seen {
    requests: Arc<std::sync::Mutex<Vec<String>>>,
    conns: Arc<AtomicUsize>,
    auth: Arc<std::sync::Mutex<Vec<String>>>,
}

async fn fake_proxy() -> (std::net::SocketAddr, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let seen = Seen::default();
    let requests = seen.requests.clone();
    let conns = seen.conns.clone();
    let auth = seen.auth.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            conns.fetch_add(1, Ordering::SeqCst);
            let requests = requests.clone();
            let auth = auth.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0_u8; 512];
                while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&buffer).into_owned();
                if let Some(line) = text.lines().next() {
                    requests.lock().expect("requests").push(line.to_owned());
                }
                for line in text.lines() {
                    if line
                        .to_ascii_lowercase()
                        .starts_with("proxy-authorization:")
                    {
                        auth.lock().expect("auth").push(line.trim().to_owned());
                    }
                }
                let body = r#"{"instruments":[{"name":"EUR_USD","type":"CURRENCY","displayName":"EUR/USD","displayPrecision":5}]}"#;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (address, seen)
}

/// A target that counts hits. If a proxied call reaches it, the proxy was
/// bypassed and the test says so.
async fn target() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .await;
            let _ = socket.shutdown().await;
        }
    });
    (address, hits)
}

async fn state() -> AppState {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([13_u8; 32], pool.clone()));
    // 69.3: rows are scoped per user; the seeded owner owns the fixtures.
    ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("owner");
    AppState::new(pool, "secret").with_secrets(Some(store))
}

async fn owner_id(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&state.pool)
        .await
        .expect("owner id")
}

/// A proxy row plus a source row that points at it. Returns `(proxy id, source id)`.
async fn attached(state: &AppState, proxy: std::net::SocketAddr, choice: &str) -> String {
    let proxy_id = "pxy-test";
    sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, created_at, user_id) \
         VALUES (?, 'owner', 'test', 'http', ?, ?, '', NULL, 1, ?)",
    )
    .bind(proxy_id)
    .bind(proxy.ip().to_string())
    .bind(i64::from(proxy.port()))
    .bind(owner_id(state).await)
    .execute(&state.pool)
    .await
    .expect("proxy row");
    let source_id = "src-test";
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, proxy_id, created_at, updated_at, user_id) VALUES (?, 'owner', 'oanda', 'test', '', 1, \
         NULL, 'new', '[]', ?, 1, 1, ?)",
    )
    .bind(source_id)
    .bind(choice)
    .bind(owner_id(state).await)
    .execute(&state.pool)
    .await
    .expect("source row");
    source_id.to_owned()
}

async fn set_default(state: &AppState, default: &str, no_proxy: &str) {
    sqlx::query(
        "INSERT OR REPLACE INTO kv (user_id, key, value, rev, updated_at, deleted) VALUES (?, ?, ?, 1, 1, 0)",
    )
    .bind(owner_id(state).await)
    .bind(net::SETTINGS_KEY)
    .bind(json!({ "default": default, "noProxy": no_proxy }).to_string())
    .execute(&state.pool)
    .await
    .expect("kv");
}

#[tokio::test]
async fn a_proxied_source_reaches_the_host_only_through_the_proxy() {
    let state = state().await;
    let (proxy, seen) = fake_proxy().await;
    let (host, hits) = target().await;
    let source = attached(&state, proxy, "pxy-test").await;
    // The default is direct: the source's own choice is what routes it.
    set_default(&state, net::DIRECT, "").await;

    let route = net::route(&state, Some(&source)).await;
    assert!(route.is_proxied(), "{route:?}");
    let answer = route
        .http(net::ClientKind::Rest)
        .get(format!("http://{host}/v3/accounts/x/instruments"))
        .send()
        .await
        .expect("answer")
        .json::<serde_json::Value>()
        .await
        .expect("json");
    assert_eq!(answer["instruments"][0]["name"], json!("EUR_USD"));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "the target was dialled directly"
    );
    let requests = seen.requests.lock().expect("requests").clone();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].starts_with(&format!("GET http://{host}/")),
        "{requests:?}"
    );
}

#[tokio::test]
async fn an_http_proxy_login_reaches_the_proxy_as_a_header() {
    let state = state().await;
    let (proxy, seen) = fake_proxy().await;
    let (host, hits) = target().await;
    let store = state.secrets().expect("secret store");
    let reference = store
        .put(Some(owner_id(&state).await), "s3cret")
        .await
        .expect("password");
    sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, created_at, user_id) \
         VALUES ('pxy-auth', 'owner', 'auth', 'http', ?, ?, 'terminal', ?, 1, ?)",
    )
    .bind(proxy.ip().to_string())
    .bind(i64::from(proxy.port()))
    .bind(&reference)
    .bind(owner_id(&state).await)
    .execute(&state.pool)
    .await
    .expect("proxy row");
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, proxy_id, created_at, updated_at, user_id) VALUES ('src-auth', 'owner', 'oanda', 'auth', \
         '', 1, NULL, 'new', '[]', 'pxy-auth', 1, 1, ?)",
    )
    .bind(owner_id(&state).await)
    .execute(&state.pool)
    .await
    .expect("source row");
    set_default(&state, net::DIRECT, "").await;

    let route = net::route(&state, Some("src-auth")).await;
    route
        .http(net::ClientKind::Rest)
        .get(format!("http://{host}/v3/accounts/a/instruments"))
        .send()
        .await
        .expect("answer through the authenticated proxy");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let sent = seen.auth.lock().expect("auth").clone();
    assert_eq!(sent.len(), 1, "the HTTP proxy got no login: {sent:?}");
    // Header names arrive lowercased over the wire; the value is the claim.
    let (name, value) = sent[0].split_once(':').expect("a header");
    assert_eq!(name.to_ascii_lowercase(), "proxy-authorization");
    assert_eq!(
        value.trim(),
        format!(
            "Basic {}",
            ocd::proxies::basic_credentials("terminal", "s3cret")
        )
    );
}

#[tokio::test]
async fn direct_ignores_the_global_default_and_the_default_routes_the_rest() {
    let state = state().await;
    let (proxy, seen) = fake_proxy().await;
    let (host, hits) = target().await;
    let source = attached(&state, proxy, net::DIRECT).await;
    set_default(&state, "pxy-test", "").await;

    // The row says direct: no proxy, even though the default names one.
    let route = net::route(&state, Some(&source)).await;
    assert!(!route.is_proxied(), "{route:?}");
    route
        .http(net::ClientKind::Rest)
        .get(format!("http://{host}/direct"))
        .send()
        .await
        .expect("direct answer");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(seen.conns.load(Ordering::SeqCst), 0);

    // A row that takes the default is proxied by it.
    sqlx::query("UPDATE sources SET proxy_id = NULL WHERE id = ?")
        .bind(&source)
        .execute(&state.pool)
        .await
        .expect("clear");
    let route = net::route(&state, Some(&source)).await;
    assert!(route.is_proxied(), "{route:?}");
}

#[tokio::test]
async fn no_proxy_bypasses_the_default_and_a_missing_profile_never_goes_direct() {
    let state = state().await;
    let (proxy, seen) = fake_proxy().await;
    let (host, hits) = target().await;
    attached(&state, proxy, "pxy-test").await;
    set_default(&state, "pxy-test", "127.0.0.1, localhost").await;

    let route = net::route(&state, None).await;
    route
        .http(net::ClientKind::Rest)
        .get(format!("http://{host}/beat"))
        .send()
        .await
        .expect("no-proxy answer");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "NO_PROXY must bypass the proxy"
    );
    assert_eq!(seen.conns.load(Ordering::SeqCst), 0);

    // A default that names a profile which is gone is an error, not a silent
    // direct connection: for a feed that is a different exit address.
    set_default(&state, "pxy-gone", "").await;
    let route = net::route(&state, None).await;
    assert!(format!("{route:?}").contains("broken"), "{route:?}");
    let refused = route.open("127.0.0.1", 9).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn the_wiring_hands_the_rows_route_to_the_venue_it_builds() {
    let state = state().await;
    let (proxy, seen) = fake_proxy().await;
    let source = attached(&state, proxy, "pxy-test").await;
    set_default(&state, net::DIRECT, "").await;
    let route = net::route(&state, Some(&source)).await;

    let fields = json!({ "token": "t", "account": "a" });
    let wired = wiring::sources_for_at(
        "oanda",
        Some(fields.as_object().expect("fields")),
        Some("http://127.0.0.1:9"),
        &route,
    );
    assert_eq!(wired.len(), 1);
    let instruments = wired[0]
        .market
        .instruments()
        .await
        .expect("instruments through the proxy");
    assert_eq!(instruments.len(), 1);
    assert_eq!(instruments[0].name, "EUR_USD");
    let requests = seen.requests.lock().expect("requests").clone();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(
        requests[0].contains("127.0.0.1:9/v3/accounts/a/instruments"),
        "{requests:?}"
    );
}

#[tokio::test]
async fn an_account_route_reads_from_its_own_row() {
    let state = state().await;
    let (proxy, _seen) = fake_proxy().await;
    attached(&state, proxy, "pxy-test").await;
    set_default(&state, net::DIRECT, "").await;
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, created_at, proxy_id, user_id) \
         VALUES ('acc-1', 'acc', 'ctrader', 'demo', 1, 'pxy-test', ?)",
    )
    .bind(owner_id(&state).await)
    .execute(&state.pool)
    .await
    .expect("account row");
    let route = net::route(&state, Some("acc-1")).await;
    assert!(route.is_proxied(), "{route:?}");
}

#[tokio::test]
async fn the_environment_is_only_a_first_run_seed() {
    let state = state().await;
    std::env::set_var("ALL_PROXY", "socks5h://black:pw@127.0.0.1:1080");
    std::env::set_var("NO_PROXY", "localhost,.internal");
    ocd::proxies::seed_from_env(&state).await;

    let seeded = net::defaults(&state).await.expect("seeded defaults");
    assert_ne!(seeded.default, net::DIRECT, "ALL_PROXY seeds the default");
    assert_eq!(seeded.no_proxy, "localhost,.internal");
    let route = net::route(&state, None).await;
    assert!(route.is_proxied(), "{route:?}");

    // The second run is a no-op: the owner's value is final.
    std::env::set_var("ALL_PROXY", "http://127.0.0.1:3128");
    ocd::proxies::seed_from_env(&state).await;
    assert_eq!(
        net::defaults(&state).await.expect("defaults").default,
        seeded.default
    );
    std::env::remove_var("ALL_PROXY");
    std::env::remove_var("NO_PROXY");
}

#[tokio::test]
async fn a_corrupt_default_is_broken_not_direct() {
    let state = state().await;
    let (host, hits) = target().await;
    sqlx::query(
        "INSERT OR REPLACE INTO kv (user_id, key, value, rev, updated_at, deleted) \
         VALUES (?, ?, '{', 1, 1, 0)",
    )
    .bind(owner_id(&state).await)
    .bind(net::SETTINGS_KEY)
    .execute(&state.pool)
    .await
    .expect("kv");
    assert!(
        net::defaults(&state).await.is_err(),
        "a corrupt row is an error"
    );
    let route = net::route(&state, None).await;
    assert!(format!("{route:?}").contains("broken"), "{route:?}");
    // The live target is up: a direct fallback would reach it and count.
    assert!(route
        .open(&host.ip().to_string(), host.port())
        .await
        .is_err());
    let error = route
        .http(net::ClientKind::Rest)
        .get(format!("http://{host}/x"))
        .send()
        .await
        .expect_err("a broken route must not reach the host");
    assert!(!error.is_timeout(), "the host is live: {error}");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "a broken route went direct");
}

#[tokio::test]
async fn a_source_route_is_validated_by_the_api() {
    use axum::{
        body::{to_bytes, Body},
        http::{header, Request, StatusCode},
    };
    use tower::ServiceExt;

    let state = state().await;
    let (proxy, _seen) = fake_proxy().await;
    attached(&state, proxy, "pxy-test").await;
    // The login and the origin guard both read the socket address.
    let with_addr =
        |mut request: Request<Body>| {
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                std::net::SocketAddr::from(([127, 0, 0, 1], 40000)),
            ));
            request
        };
    let login = ocd::app(state.clone())
        .oneshot(with_addr(
            Request::builder()
                .method("POST")
                .uri("/api/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "password": "secret" }).to_string()))
                .expect("login"),
        ))
        .await
        .expect("router");
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned();

    let create = |body: serde_json::Value| {
        with_addr(
            Request::builder()
                .method("POST")
                .uri("/api/sources")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie.clone())
                .body(Body::from(body.to_string()))
                .expect("request"),
        )
    };
    let typo = ocd::app(state.clone())
        .oneshot(create(json!({
            "kind": "oanda",
            "label": "typo",
            "fields": { "token": "t", "account": "a" },
            "proxyId": "pxy-missing",
        })))
        .await
        .expect("router");
    assert_eq!(typo.status(), StatusCode::BAD_REQUEST);
    let answer = to_bytes(typo.into_body(), 4096).await.expect("body");
    let answer: serde_json::Value = serde_json::from_slice(&answer).expect("json");
    assert!(
        answer["error"]["message"]
            .as_str()
            .expect("message")
            .contains("proxyId"),
        "{answer}"
    );

    let created = ocd::app(state.clone())
        .oneshot(create(json!({
            "kind": "oanda",
            "label": "routed",
            "fields": { "token": "t", "account": "a" },
            "proxyId": "pxy-test",
        })))
        .await
        .expect("router");
    let status = created.status();
    let body = to_bytes(created.into_body(), 8192).await.expect("body");
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(body["proxyId"], json!("pxy-test"));
}

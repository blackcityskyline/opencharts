//! 66.4 — a failing proxy changes the row's state and never turns into a
//! silent direct connection; a row that opted in falls back and says so.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use axum::extract::{Path, State};
use axum::Json;
use ocd::{
    db,
    net::{self, ProxyHealth, Route},
    proxies::{Kind, Profile},
    sources, AppState,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn profile(proxy: std::net::SocketAddr) -> Profile {
    Profile {
        kind: Kind::Http,
        host: proxy.ip().to_string(),
        port: proxy.port(),
        username: String::new(),
        password: String::new(),
    }
}

/// A target that counts accepted connections: any hit means a direct dial.
/// The listener increments on `accept`, which can run after the client's
/// `connect` returns; wait for the count instead of racing it.
async fn until(counter: &AtomicUsize, expected: usize) {
    for _ in 0..200 {
        if counter.load(Ordering::SeqCst) >= expected {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "the target saw {} connections, expected at least {expected}",
        counter.load(Ordering::SeqCst)
    );
}

async fn target() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            // The stream is over immediately: the proxy will drop the tunnel.
            drop(socket);
        }
    });
    (address, hits)
}

/// A CONNECT proxy whose first tunnel it then cuts, and whose later
/// connections it closes without an answer: a proxy that dies mid-stream and
/// stays dead.
async fn dying_proxy(upstream: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let mut first = true;
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            if !first {
                // No answer at all: a dead hop.
                let _ = socket.shutdown().await;
                continue;
            }
            first = false;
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
            let Ok(upstream_socket) = tokio::net::TcpStream::connect(upstream).await else {
                return;
            };
            if socket
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .await
                .is_err()
            {
                return;
            }
            // The tunnel is gone as soon as the handshake ends.
            drop(upstream_socket);
            let _ = socket.shutdown().await;
        }
    });
    address
}

/// A proxy that never answers: every connection is closed at once.
async fn dead_proxy() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let _ = socket.shutdown().await;
        }
    });
    address
}

#[tokio::test]
async fn a_dead_proxy_never_turns_into_a_direct_request() {
    let (host, hits) = target().await;
    let proxy = dying_proxy(host).await;
    let health = Arc::new(ProxyHealth::default());
    let route = Route::proxied(profile(proxy), "").watching(health.clone(), "row-a", false);
    assert!(!route.allows_fallback());

    // The stream comes up through the proxy, then the proxy cuts it: the
    // client sees EOF.
    let mut stream = route
        .open("target.test", host.port())
        .await
        .unwrap_or_else(|failure| panic!("tunnel: {}", failure.message));
    let mut buffer = [0_u8; 8];
    assert_eq!(stream.read(&mut buffer).await.expect("eof"), 0);
    until(&hits, 1).await;

    // The reconnect must fail on the proxy, not leave directly through it.
    let failure = route
        .open("target.test", host.port())
        .await
        .expect_err("the proxy is dead");
    assert!(!failure.message.is_empty());
    assert_eq!(
        health.class("row-a").as_deref(),
        Some(failure.class),
        "the class is what the row shows"
    );
    // Give a stray direct dial time to land before saying there was none.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a direct request escaped the failed proxy"
    );
}

#[tokio::test]
async fn a_fallback_row_switches_to_direct_and_says_so() {
    let (host, hits) = target().await;
    let proxy = dead_proxy().await;
    let health = Arc::new(ProxyHealth::default());
    let route = Route::proxied(profile(proxy), "").watching(health.clone(), "row-b", true);

    // The proxy is dead, the row allows the fallback: the call goes direct and
    // the failure stays recorded so the Owner sees the proxy is broken.
    route
        .open("127.0.0.1", host.port())
        .await
        .unwrap_or_else(|failure| panic!("the direct fallback: {}", failure.message));
    until(&hits, 1).await;
    assert_eq!(health.class("row-b").as_deref(), Some("proxy"));

    // The HTTP client follows the same recorded failure into a direct build.
    let _ = route
        .http(net::ClientKind::Rest)
        .get(format!("http://127.0.0.1:{}/x", host.port()))
        .send()
        .await;
    until(&hits, 2).await;
}

#[tokio::test]
async fn the_row_says_proxy_error_until_a_dial_succeeds() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let owner_id = ocd::users::ensure_owner(&state.pool, "owner")
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, proxy_id, created_at, updated_at, user_id) VALUES ('src-1', 'owner', 'oanda', 'test', '', \
         1, NULL, 'ok', '[]', NULL, 1, 1, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("source row");

    sources::report_proxy_failure(&state.pool, owner_id, "src-1", "connect").await;
    let row = &sources::rows(&state.pool, owner_id).await.expect("rows")[0];
    assert_eq!(row.status, "proxy_error");
    assert_eq!(row.status_detail, "connect");
    // The Sources page reads both, together with the route it resolves to.
    let view = sources::view(&state, row.clone()).await;
    assert_eq!(view.status_detail, "connect");
    assert_eq!(view.proxy_name, "Direct (global default)");

    // A recovered dial clears the class, and a plain status clears the detail.
    sources::report_status(&state.pool, owner_id, "src-1", "ok").await;
    let row = &sources::rows(&state.pool, owner_id).await.expect("rows")[0];
    assert_eq!(row.status, "ok");
    assert_eq!(row.status_detail, "");
}

#[tokio::test]
async fn the_fallback_flag_and_the_route_label_come_from_the_row() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, \
         created_at) VALUES ('pxy-1', 'owner', 'box', 'socks5h', '127.0.0.1', 1080, '', NULL, 1)",
    )
    .execute(&state.pool)
    .await
    .expect("proxy row");
    sqlx::query(
        "INSERT OR REPLACE INTO kv (key, value, rev, updated_at, deleted) VALUES (?, ?, 1, 1, 0)",
    )
    .bind(net::SETTINGS_KEY)
    .bind(r#"{"default":"pxy-1","noProxy":""}"#)
    .execute(&state.pool)
    .await
    .expect("kv");
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, secret_id, status, \
         symbols, proxy_id, created_at, updated_at) VALUES ('src-2', 'owner', 'oanda', 'test', '', \
         1, NULL, 'new', '[]', NULL, 1, 1)",
    )
    .execute(&state.pool)
    .await
    .expect("source row");

    let patched = sources::patch(
        State(state.clone()),
        None,
        Path("src-2".to_owned()),
        Json(serde_json::from_value(serde_json::json!({ "fallbackDirect": true })).expect("body")),
    )
    .await
    .expect("patch");
    assert!(patched.0.fallback_direct);
    assert_eq!(patched.0.proxy_name, "Global default — box (socks5h)");
    assert_eq!(patched.0.proxy_used.as_deref(), Some("pxy-1"));

    // The feed reads the same flag: a route for this row may fall back.
    let route = net::route(&state, Some("src-2")).await;
    assert!(route.is_proxied());
    assert!(route.allows_fallback());
}

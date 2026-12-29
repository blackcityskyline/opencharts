mod support;
use std::{net::SocketAddr, time::Duration};

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use ocd::{app, db, AppState, ServerEvent};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tower::ServiceExt;

/// A hand-rolled websocket client: the crate has no client dependency and this
/// test only needs the server's unmasked text frames.
struct Client {
    stream: TcpStream,
}

impl Client {
    async fn connect(addr: SocketAddr, token: Option<&str>) -> (u16, Option<Self>) {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let cookie = token
            .map(|token| format!("Cookie: ocd_session={token}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{cookie}\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("handshake");
        let head = read_head(&mut stream).await;
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .expect("status")
            .parse()
            .expect("status code");
        (status, (status == 101).then_some(Self { stream }))
    }

    async fn read_frame(&mut self) -> Option<(u8, Vec<u8>)> {
        let mut head = [0u8; 2];
        if self.stream.read_exact(&mut head).await.is_err() {
            return None;
        }
        let opcode = head[0] & 0x0f;
        let masked = head[1] & 0x80 != 0;
        let length = support::ws_frame_length(&mut self.stream, u64::from(head[1] & 0x7f)).await;
        let mut payload = vec![0u8; length as usize];
        self.stream.read_exact(&mut payload).await.expect("payload");
        if masked {
            let mut mask = [0u8; 4];
            self.stream.read_exact(&mut mask).await.expect("mask");
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        Some((opcode, payload))
    }

    /// The status code of the server's close frame, if it sent one.
    async fn close_code(&mut self) -> Option<u16> {
        loop {
            match self.read_frame().await {
                Some((0x8, payload)) if payload.len() >= 2 => {
                    return Some(u16::from_be_bytes([payload[0], payload[1]]));
                }
                Some((0x8, _)) | None => return None,
                _ => {}
            }
        }
    }

    async fn next_text(&mut self) -> Value {
        loop {
            match self.read_frame().await {
                Some((0x1, payload)) => return serde_json::from_slice(&payload).expect("json"),
                Some((0x8, _)) | None => panic!("server closed the socket"),
                _ => {}
            }
        }
    }

    /// EOF or a close frame: the server dropped the socket.
    async fn wait_for_close(&mut self) -> bool {
        loop {
            match self.read_frame().await {
                Some((0x8, _)) | None => return true,
                _ => {}
            }
        }
    }

    async fn send_text(&mut self, text: &str) {
        // Zero mask key is legal and keeps the test reader simple.
        let payload = text.as_bytes();
        let mut frame = if payload.len() < 126 {
            vec![0x81, 0x80 | payload.len() as u8, 0, 0, 0, 0]
        } else {
            // 16-bit length, then the (zero) mask key.
            let length = (payload.len() as u16).to_be_bytes();
            vec![0x81, 0x80 | 126, length[0], length[1], 0, 0, 0, 0]
        };
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame).await.expect("frame");
    }
}

async fn read_head(stream: &mut TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    while !buffer.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).await.expect("header byte");
        buffer.push(byte[0]);
    }
    String::from_utf8(buffer).expect("utf-8 head")
}

fn request(method: Method, uri: &str, body: Option<Value>, token: &str) -> Request<Body> {
    support::request(method, uri, body, Some(token))
}

/// A second user's session cookie; the owner is the one `start` logged in.
async fn user_session(state: &AppState, name: &str, password: &str) -> String {
    ocd::users::create_user(&state.pool, name, password)
        .await
        .expect("second user");
    let response = app(state.clone())
        .oneshot(request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": name, "password": password })),
            "",
        ))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    response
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
        .to_owned()
}

async fn two_clients(addr: SocketAddr, token: &str) -> (Client, Client) {
    let (_, mut first) = Client::connect(addr, Some(token)).await;
    let (_, mut second) = Client::connect(addr, Some(token)).await;
    (
        first.take().expect("first upgraded"),
        second.take().expect("second upgraded"),
    )
}

async fn start() -> (SocketAddr, AppState, String) {
    start_with(None).await
}

async fn start_with(idle: Option<Duration>) -> (SocketAddr, AppState, String) {
    let mut state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state.interest().set_instruments(&[
        support::instrument("EUR_USD", "CURRENCY", "EUR/USD", 5, 0.05),
        support::instrument("DE30_EUR", "CFD", "Germany 40", 1, 0.05),
    ]);
    if let Some(idle) = idle {
        state = state.with_ws_idle(idle);
    }
    let response = app(state.clone())
        .oneshot(request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            "",
        ))
        .await
        .expect("router");
    let token = response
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

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let served = state.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(served).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    (addr, state, token)
}

/// 70.3 batch D: when the hub gives up on a tab (`try_send` fails on a full
/// queue) it drops the sender. The socket must end, not re-poll a ready
/// `None` arm forever and pin a worker.
#[tokio::test]
async fn a_dropped_registry_ends_the_socket_instead_of_spinning() {
    let (addr, state, token) = start().await;
    let (status, client) = Client::connect(addr, Some(&token)).await;
    assert_eq!(status, 101);
    let mut client = client.expect("upgraded");
    // The first frame is the state snapshot: the tab is registered.
    let _ = client.next_text().await;
    let owner: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    // The socket is not read, so its writer blocks after a frame or two and
    // the queue fills; the hub drops the tab on the first failed send.
    let big = "x".repeat(512 * 1024);
    let mut dropped = false;
    for _ in 0..200 {
        if !state.captures().send(&big, Some(owner)) {
            dropped = true;
            break;
        }
    }
    assert!(
        dropped,
        "the queue never filled; the test cannot reach the drop"
    );
    // Read the queued frames out; after the drain the socket sees `None`.
    assert!(
        timeout(Duration::from_secs(10), client.wait_for_close())
            .await
            .expect("the socket neither ended nor answered"),
        "a dropped registry must end the socket"
    );
}

#[tokio::test]
async fn a_write_reaches_every_other_client() {
    let (addr, state, token) = start().await;
    let (mut first, mut second) = two_clients(addr, &token).await;

    let response = app(state.clone())
        .oneshot(request(
            Method::PUT,
            "/api/kv/oc_probe",
            Some(json!({ "value": "v" })),
            &token,
        ))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);

    for socket in [&mut first, &mut second] {
        let message = loop {
            let message = timeout(Duration::from_secs(5), socket.next_text())
                .await
                .expect("kv message arrived");
            // The socket opens with its upstream state; the kv follows.
            if message["t"] == "kv" {
                break message;
            }
        };
        assert_eq!(message["key"], "oc_probe");
        assert_eq!(message["rev"], 1);
    }
}

/// 69.8: a settings document is the account's, so a write announces itself on
/// every socket of that user (and only his), with the namespace and the rev
/// the other device needs to fetch. Every successful write announces — create,
/// update, delete — and a refused one announces nothing.
#[tokio::test]
async fn a_settings_write_reaches_the_users_sockets() {
    let (addr, state, token) = start().await;
    let (mut first, mut second) = two_clients(addr, &token).await;

    for (index, (method, uri, body)) in [
        (
            Method::PUT,
            "/api/settings/layouts",
            json!({ "doc": { "active": "desk" }, "baseRev": null }),
        ),
        (
            Method::PUT,
            "/api/settings/layouts",
            json!({ "doc": { "active": "desk 2" }, "baseRev": 1 }),
        ),
        (
            Method::DELETE,
            "/api/settings/layouts?baseRev=2",
            json!(null),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let response = app(state.clone())
            .oneshot(request(
                method.clone(),
                uri,
                (method != Method::DELETE).then_some(body),
                &token,
            ))
            .await
            .expect("router");
        assert!(
            response.status().is_success(),
            "{uri} answered {}",
            response.status()
        );
        let expected = index as i64 + 1;
        for socket in [&mut first, &mut second] {
            let message = loop {
                let message = timeout(Duration::from_secs(5), socket.next_text())
                    .await
                    .expect("settings message arrived");
                if message["t"] == "settings.changed" {
                    break message;
                }
            };
            assert_eq!(message["ns"], "layouts");
            assert_eq!(message["rev"], expected, "{uri} announced the wrong rev");
        }
    }

    // A stale write is refused and silent: the next message these sockets can
    // get is one they asked for, so nothing arriving is the assertion.
    let refused = app(state.clone())
        .oneshot(request(
            Method::PUT,
            "/api/settings/layouts",
            Some(json!({ "doc": { "active": "loser" }, "baseRev": 1 })),
            &token,
        ))
        .await
        .expect("router");
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    // Fence the silence with a real event on the same ordered channel: any
    // announcement from the refused write arrives before this fence.
    state.announce(ServerEvent::Kv {
        key: "settings-fence".to_owned(),
        rev: 99,
        user_id: 1,
    });
    loop {
        let message = timeout(Duration::from_secs(5), first.next_text())
            .await
            .expect("the fence arrived");
        if message["t"] == "kv" && message["key"] == "settings-fence" {
            break;
        }
        assert_ne!(
            message["t"], "settings.changed",
            "a refused write announced itself: {message}"
        );
    }
}

#[tokio::test]
async fn a_settings_write_stays_with_its_user() {
    let (addr, state, token) = start().await;
    let second = user_session(&state, "second", "pw2").await;
    let (_, mut other) = Client::connect(addr, Some(&second)).await;
    let (_, mut owner) = Client::connect(addr, Some(&token)).await;
    let mut other = other.take().expect("other upgraded");
    let mut owner = owner.take().expect("owner upgraded");

    let response = app(state.clone())
        .oneshot(request(
            Method::PUT,
            "/api/settings/layouts",
            Some(json!({ "doc": { "active": "desk" }, "baseRev": null })),
            &token,
        ))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);

    // The owner does hear it in this very run, so silence below means the
    // filter works rather than that nothing was announced.
    let heard = loop {
        let message = timeout(Duration::from_secs(5), owner.next_text())
            .await
            .expect("the owner's socket heard nothing");
        if message["t"] == "settings.changed" {
            break message;
        }
    };
    assert_eq!(heard["ns"], "layouts");

    // Fence his socket with an event addressed to him; the owner's settings
    // write would have arrived before it had the filter leaked.
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second user");
    std::mem::drop(owner);
    state.announce(ServerEvent::Kv {
        key: "other-user-fence".to_owned(),
        rev: 7,
        user_id: second_id,
    });
    loop {
        let message = timeout(Duration::from_secs(5), other.next_text())
            .await
            .expect("the fence arrived");
        if message["t"] == "kv" && message["key"] == "other-user-fence" {
            break;
        }
        assert_ne!(
            message["t"], "settings.changed",
            "the other user heard a settings write: {message}"
        );
    }
}

#[tokio::test]
async fn an_alert_reaches_the_socket() {
    let (addr, state, token) = start().await;
    let (_, Some(mut socket)) = Client::connect(addr, Some(&token)).await else {
        panic!("socket upgraded");
    };

    state.announce(ServerEvent::Alert {
        id: 7,
        symbol: "EURUSD".to_owned(),
        kind: "horizontal".to_owned(),
        price: 1.2,
        ts: 1_001,
        message: "EURUSD crossed horizontal at 1.2".to_owned(),
        script_id: None,
        script_version: None,
        bar_time: None,
        // The harness logs in as the owner, the first user row (id 1).
        user_id: 1,
    });

    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("alert message arrived");
        if message["t"] == "alert" {
            assert_eq!(message["id"], 7);
            assert_eq!(message["symbol"], "EURUSD");
            assert_eq!(message["kind"], "horizontal");
            assert_eq!(message["price"], 1.2);
            assert_eq!(message["message"], "EURUSD crossed horizontal at 1.2");
            break;
        }
    }
}

#[tokio::test]
async fn a_socket_asking_for_more_than_a_hundred_symbols_is_refused() {
    let (addr, state, token) = start().await;
    let (_, Some(mut socket)) = Client::connect(addr, Some(&token)).await else {
        panic!("socket upgraded");
    };

    let many: Vec<String> = (0..101).map(|index| format!("SYM{index:03}")).collect();
    socket
        .send_text(&json!({ "t": "interest", "symbols": many }).to_string())
        .await;

    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("error message arrived");
        if message["t"] == "error" {
            assert_eq!(message["code"], "interest_too_large");
            break;
        }
    }
    // The oversized request changed nothing.
    assert!(state.interest().all().is_empty());
}

#[tokio::test]
async fn a_tab_asking_for_de30_eur_receives_its_ticks() {
    let (addr, state, token) = start().await;
    let (_, Some(mut socket)) = Client::connect(addr, Some(&token)).await else {
        panic!("socket upgraded");
    };
    socket
        .send_text(r#"{"t":"interest","symbols":["DE30EUR"]}"#)
        .await;

    for _ in 0..100 {
        if state.interest().all() == ["DE30_EUR"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(state.interest().all(), ["DE30_EUR"]);

    // Ticks carry terminal ids; the venue spelling never reaches a socket.
    state.announce(ServerEvent::Tick {
        instrument: "DE30EUR".to_owned(),
        bid: 1.0,
        ask: 1.1,
        ts: 5,
    });

    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("tick arrived");
        if message["t"] == "tick" {
            assert_eq!(message["symbol"], "DE30EUR", "the terminal's own name");
            assert_eq!(message["bid"], 1.0);
            break;
        }
    }
}

#[tokio::test]
async fn a_silent_socket_is_dropped_and_its_interest_released() {
    let (addr, state, token) = start_with(Some(Duration::from_millis(90))).await;
    let (_, Some(mut socket)) = Client::connect(addr, Some(&token)).await else {
        panic!("socket upgraded");
    };
    socket
        .send_text(r#"{"t":"interest","symbols":["EURUSD"]}"#)
        .await;

    for _ in 0..100 {
        if !state.interest().all().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(state.interest().all(), ["EUR_USD"]);

    // A raw client never answers the server's ping, so the idle check drops it.
    timeout(Duration::from_secs(2), socket.wait_for_close())
        .await
        .expect("socket closed");
    assert!(state.interest().all().is_empty());
}

#[tokio::test]
async fn an_expired_session_closes_the_upgraded_socket_with_4401() {
    let (addr, state, token) = start().await;
    sqlx::query("UPDATE sessions SET expires_at = 0")
        .execute(&state.pool)
        .await
        .expect("expire");
    let (status, socket) = Client::connect(addr, Some(&token)).await;
    // 401 would be a 1006 handshake failure in the browser: it would retry
    // every 3 s forever. The upgrade must succeed and carry the close code.
    assert_eq!(status, 101, "the upgrade must reach the browser");
    let mut socket = socket.expect("upgraded");
    let code = timeout(Duration::from_secs(5), socket.close_code())
        .await
        .expect("close frame");
    assert_eq!(code, Some(4401));
}

#[tokio::test]
async fn an_unknown_session_token_closes_the_upgraded_socket_with_4401() {
    let (addr, state, _token) = start().await;
    sqlx::query("DELETE FROM sessions")
        .execute(&state.pool)
        .await
        .expect("revoke");
    let (status, socket) = Client::connect(addr, Some("revoked")).await;
    assert_eq!(status, 101, "the upgrade must reach the browser");
    let mut socket = socket.expect("upgraded");
    let code = timeout(Duration::from_secs(5), socket.close_code())
        .await
        .expect("close frame");
    assert_eq!(code, Some(4401));
}

#[tokio::test]
async fn the_socket_needs_a_session() {
    let (addr, _, _) = start().await;
    let (status, _) = Client::connect(addr, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED.as_u16());
}

/// A server whose cookie-free networks are `spec`, with no session anywhere.
async fn start_open_nets(spec: &str) -> SocketAddr {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret").with_open_nets(spec);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(state).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    addr
}

#[tokio::test]
async fn a_socket_from_an_open_network_needs_no_session() {
    let addr = start_open_nets("127.0.0.0/8").await;
    let (status, socket) = Client::connect(addr, None).await;
    assert_eq!(status, 101);
    assert!(socket.is_some(), "the upgrade must reach the client");
}

#[tokio::test]
async fn a_socket_outside_the_open_networks_still_needs_a_session() {
    let addr = start_open_nets("198.51.100.0/24").await;
    let (status, _) = Client::connect(addr, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED.as_u16());
}

#[tokio::test]
async fn a_socket_opened_from_a_foreign_origin_is_refused() {
    let (addr, _, token) = start().await;
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let request = format!(
        "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
         Origin: https://evil.example\r\nCookie: ocd_session={token}\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("handshake");
    let head = read_head(&mut stream).await;
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .expect("status")
        .parse()
        .expect("status code");
    assert_eq!(status, StatusCode::FORBIDDEN.as_u16());
}

/// Opcode, payload, arrival.
type Frame = (u8, Vec<u8>, std::time::Instant);

/// Reads frames in the background and stamps their arrival, so a test can
/// flood the server without the socket's own backpressure deciding the outcome.
struct Drain {
    frames: std::sync::Arc<std::sync::Mutex<Vec<Frame>>>,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn drain(mut socket: Client) -> Drain {
    let frames = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (seen, gone, halt) = (frames.clone(), closed.clone(), stop.clone());
    tokio::spawn(async move {
        loop {
            if halt.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let frame = tokio::time::timeout(Duration::from_millis(100), socket.read_frame()).await;
            match frame {
                Ok(Some((opcode, payload))) => {
                    seen.lock()
                        .expect("frames")
                        .push((opcode, payload, std::time::Instant::now()));
                }
                Ok(None) => {
                    gone.store(true, std::sync::atomic::Ordering::SeqCst);
                    return;
                }
                Err(_) => {} // idle poll, check the stop flag again
            }
        }
    });
    Drain {
        frames,
        closed,
        stop,
    }
}

fn texts(drain: &Drain) -> Vec<Value> {
    drain
        .frames
        .lock()
        .expect("frames")
        .iter()
        .filter(|(opcode, _, _)| *opcode == 0x1)
        .map(|(_, payload, _)| serde_json::from_slice(payload).expect("json"))
        .collect()
}

/// Ticks of one symbol, with the instant each frame arrived.
fn arrived(drain: &Drain, symbol: &str) -> Vec<(std::time::Instant, Value)> {
    drain
        .frames
        .lock()
        .expect("frames")
        .iter()
        .filter(|(opcode, _, _)| *opcode == 0x1)
        .filter_map(|(_, payload, at)| {
            let message: Value = serde_json::from_slice(payload).expect("json");
            (message["t"] == "tick" && message["symbol"] == symbol).then_some((*at, message))
        })
        .collect()
}

#[tokio::test]
async fn a_tick_flood_never_closes_a_socket() {
    use std::sync::atomic::Ordering;

    let (addr, state, token) = start().await;
    let (_, Some(idle)) = Client::connect(addr, Some(&token)).await else {
        panic!("idle upgraded");
    };
    let (_, Some(mut watcher)) = Client::connect(addr, Some(&token)).await else {
        panic!("watcher upgraded");
    };
    watcher
        .send_text(r#"{"t":"interest","symbols":["EURUSD"]}"#)
        .await;
    for _ in 0..100 {
        if state.interest().all() == ["EUR_USD"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(state.interest().all(), ["EUR_USD"]);

    let idle = drain(idle);
    let watcher = drain(watcher);

    // 100 000 ticks over 12 symbols, in well under the 2 s the diagnosis
    // measured; the point is the volume, not a sleep.
    let symbols = [
        "EURUSD", "S1", "S2", "S3", "S4", "S5", "S6", "S7", "S8", "S9", "S10", "S11",
    ];
    let started = std::time::Instant::now();
    let mut kv_sent = false;
    for index in 0..100_000u64 {
        state.announce(ServerEvent::Tick {
            instrument: symbols[(index % 12) as usize].to_owned(),
            bid: 1.0 + index as f64 * 1e-6,
            ask: 1.1 + index as f64 * 1e-6,
            ts: 1 + (index / 10) as i64,
        });
        if index == 50_000 && !kv_sent {
            let response = app(state.clone())
                .oneshot(request(
                    Method::PUT,
                    "/api/kv/oc_flood",
                    Some(json!({ "value": "during" })),
                    &token,
                ))
                .await
                .expect("router");
            assert_eq!(response.status(), StatusCode::OK);
            kv_sent = true;
        }
        if index % 2_000 == 0 {
            tokio::task::yield_now().await;
        }
    }
    let flood = started.elapsed();
    assert!(flood < Duration::from_secs(10), "flood took {flood:?}");

    // One last, unmistakable tick: the watcher must end on this value.
    state.announce(ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 999.5,
        ask: 999.6,
        ts: 10_000,
    });
    // Wait for it instead of guessing a sleep: a conflating socket only sends
    // the newest value at its next flush.
    for _ in 0..50 {
        if arrived(&watcher, "EURUSD")
            .last()
            .is_some_and(|(_, message)| message["bid"] == 999.5)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let idle_closed = idle.closed.load(Ordering::SeqCst);
    let watcher_closed = watcher.closed.load(Ordering::SeqCst);
    idle.stop.store(true, Ordering::SeqCst);
    watcher.stop.store(true, Ordering::SeqCst);
    assert!(
        !idle_closed,
        "the no-interest socket was closed during the flood"
    );
    assert!(
        !watcher_closed,
        "the watching socket was closed during the flood"
    );

    // The kv written in the middle of the flood reached both sockets.
    for (name, socket) in [("idle", &idle), ("watcher", &watcher)] {
        assert!(
            texts(socket)
                .iter()
                .any(|message| message["t"] == "kv" && message["key"] == "oc_flood"),
            "{name} missed the kv event published during the flood: {:?}",
            texts(socket)
        );
    }

    // The newest value, with its own timestamp, arrives last.
    let ticks = arrived(&watcher, "EURUSD");
    assert!(!ticks.is_empty(), "the watcher received no EURUSD tick");
    let (_, last) = ticks.last().expect("last");
    assert_eq!(last["bid"], 999.5);
    assert_eq!(last["ask"], 999.6);
    assert_eq!(last["ts"], 10_000);

    // At most ten per second in any one-second window, measured on arrival.
    for (index, (from, _)) in ticks.iter().enumerate() {
        let in_window = ticks[index..]
            .iter()
            .take_while(|(at, _)| *at < *from + Duration::from_millis(1_000))
            .count();
        assert!(
            in_window <= 10,
            "{in_window} ticks in one second is more than 10/s: {:?}",
            ticks
                .iter()
                .map(|(_, m)| m["bid"].clone())
                .collect::<Vec<_>>()
        );
    }
}

#[tokio::test]
async fn a_control_bus_lag_closes_with_4000_resync() {
    let (addr, state, token) = start().await;
    let (_, Some(mut socket)) = Client::connect(addr, Some(&token)).await else {
        panic!("upgraded");
    };

    // Big values fill the socket buffer, so the server's own write stalls and
    // its receiver falls behind the control channel.
    for index in 0..4_000i64 {
        state.announce(ServerEvent::Kv {
            key: "x".repeat(4_000),
            rev: index,
            user_id: 0,
        });
    }

    let code = timeout(Duration::from_secs(10), socket.close_code())
        .await
        .expect("a close frame, not a bare EOF");
    assert_eq!(code, Some(4000));
}

#[tokio::test]
async fn a_valid_session_cookie_wins_on_an_open_network_socket() {
    let mut state =
        AppState::new(db::open_memory().await.expect("db"), "secret").with_open_nets("127.0.0.0/8");
    state.interest().set_instruments(&[support::instrument(
        "EUR_USD", "CURRENCY", "EUR/USD", 5, 0.05,
    )]);
    let response = app(state.clone())
        .oneshot(request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            "",
        ))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let _owner = response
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
    let second = user_session(&state, "second", "pw2").await;
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second user");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let served = state.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(served).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    let (status, socket) = Client::connect(addr, Some(&second)).await;
    assert_eq!(status, 101);
    let mut socket = socket.expect("upgraded");
    state.announce(ServerEvent::Kv {
        key: "second-user-fence".to_owned(),
        rev: 1,
        user_id: second_id,
    });
    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("event arrived");
        if message["t"] == "kv" && message["key"] == "second-user-fence" {
            break;
        }
    }
}

use std::{net::SocketAddr, time::Duration};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
};
use ocd::{app, db, oanda::Instrument, AppState, ServerEvent};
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
        let mut length = u64::from(head[1] & 0x7f);
        if length == 126 {
            let mut bytes = [0u8; 2];
            self.stream.read_exact(&mut bytes).await.expect("length");
            length = u64::from(u16::from_be_bytes(bytes));
        } else if length == 127 {
            let mut bytes = [0u8; 8];
            self.stream.read_exact(&mut bytes).await.expect("length");
            length = u64::from_be_bytes(bytes);
        }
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
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, format!("ocd_session={token}"))
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn start() -> (SocketAddr, AppState, String) {
    start_with(None).await
}

async fn start_with(idle: Option<Duration>) -> (SocketAddr, AppState, String) {
    let mut state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state.interest().set_instruments(&[
        Instrument {
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            margin_rate: 0.05,
        },
        Instrument {
            name: "DE30_EUR".to_owned(),
            kind: "CFD".to_owned(),
            display_name: "Germany 40".to_owned(),
            display_precision: 1,
            margin_rate: 0.05,
        },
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
        axum::serve(listener, app(served)).await.expect("serve");
    });
    (addr, state, token)
}

#[tokio::test]
async fn a_write_reaches_every_other_client() {
    let (addr, state, token) = start().await;
    let (_, mut first) = Client::connect(addr, Some(&token)).await;
    let (_, mut second) = Client::connect(addr, Some(&token)).await;
    let (mut first, mut second) = (
        first.take().expect("first upgraded"),
        second.take().expect("second upgraded"),
    );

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

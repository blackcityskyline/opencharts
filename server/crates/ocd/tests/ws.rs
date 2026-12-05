use std::{net::SocketAddr, time::Duration};

use axum::{
    body::Body,
    extract::ConnectInfo,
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

    async fn next_text(&mut self) -> Value {
        loop {
            let mut head = [0u8; 2];
            self.stream.read_exact(&mut head).await.expect("frame head");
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
            match opcode {
                0x1 => return serde_json::from_slice(&payload).expect("json"),
                0x8 => panic!("server closed the socket"),
                _ => {}
            }
        }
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
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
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
async fn the_socket_needs_a_session() {
    let (addr, _, _) = start().await;
    let (status, _) = Client::connect(addr, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED.as_u16());
}

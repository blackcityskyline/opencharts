//! Every venue behind the same API (docs/ROADMAP.md → 25.8): symbols with a
//! source, candles and ticks routed by the resolver, alerts keyed by terminal
//! id, and one dead venue leaving the rest alone.
//!
//! The fixtures are captured replies, served by a local mock, so the real
//! parsing and the real router are exercised together.

use std::{net::SocketAddr, time::Duration};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    app, db,
    oanda::Instrument,
    pricing::{Backoff, BoxFuture, LineFeed, PriceSource, Pricing, Tick},
    source::SourceId,
    AppState, ServerEvent,
};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tower::ServiceExt;

const SPOT_INFO: &str = include_str!("../../../fixtures/binance-spot-exchangeinfo.json");
const LINEAR_INFO: &str = include_str!("../../../fixtures/bybit-linear-instruments-info.json");
const LINEAR_KLINE: &str = include_str!("../../../fixtures/bybit-linear-kline.json");
const LINEAR_CLOSED: &str = include_str!("../../../fixtures/bybit-linear-closed-ftt.json");

// ── scaffolding ───────────────────────────────────────────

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

async fn login(state: &AppState) -> String {
    let response = app(state.clone())
        .oneshot(request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            "",
        ))
        .await
        .expect("router");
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

async fn body_json<T: serde::de::DeserializeOwned>(response: Response) -> T {
    let bytes = to_bytes(response.into_body(), 1 << 22).await.expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

/// Serves the captured replies by path: exchangeInfo, instruments-info, kline.
async fn mock_venue() -> SocketAddr {
    use axum::routing::get;

    async fn reply(uri: axum::http::Uri) -> &'static str {
        let path = uri.path();
        if path.contains("instruments-info") {
            LINEAR_INFO
        } else if path.contains("kline") {
            LINEAR_KLINE
        } else {
            SPOT_INFO
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().fallback(get(reply)))
            .await
            .expect("serve");
    });
    addr
}

/// Serves one captured reply for every path (a listing that is all one state).
async fn mock_body(body: &'static str) -> SocketAddr {
    use axum::routing::get;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(
            listener,
            axum::Router::new().fallback(get(move || async move { body })),
        )
        .await
        .expect("serve");
    });
    addr
}

/// A hand-rolled websocket client (the crate has no client dependency).
struct Socket {
    stream: TcpStream,
}

impl Socket {
    async fn connect(addr: SocketAddr, token: &str) -> Self {
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
             Cookie: ocd_session={token}\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("handshake");
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while !buffer.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.expect("header byte");
            buffer.push(byte[0]);
        }
        let head = String::from_utf8(buffer).expect("utf-8 head");
        assert!(
            head.starts_with("HTTP/1.1 101"),
            "socket upgraded: {}",
            head.lines().next().unwrap_or_default()
        );
        Self { stream }
    }

    async fn send_text(&mut self, text: &str) {
        let payload = text.as_bytes();
        assert!(payload.len() < 126, "test frames stay short");
        let mut frame = vec![0x81, 0x80 | payload.len() as u8, 0, 0, 0, 0];
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame).await.expect("frame");
    }

    async fn next_text(&mut self) -> Value {
        loop {
            let mut head = [0u8; 2];
            self.stream.read_exact(&mut head).await.expect("frame head");
            let opcode = head[0] & 0x0f;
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
            if opcode == 0x1 {
                return serde_json::from_slice(&payload).expect("json");
            }
            assert_ne!(opcode, 0x8, "server closed the socket");
        }
    }
}

fn instrument(name: &str) -> Instrument {
    Instrument {
        market_hours: None,
        name: name.to_owned(),
        kind: "CRYPTO".to_owned(),
        display_name: name.replace("USDT", "/USDT"),
        display_precision: 2,
        quote_currency: String::new(),
        margin_rate: 1.0,
    }
}

/// A fake venue stream: one line per tick, or a connect failure.
struct FakeVenue {
    id: SourceId,
    lines: Vec<String>,
    down: bool,
}

impl FakeVenue {
    fn up(id: SourceId, lines: &[&str]) -> Self {
        Self {
            id,
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
            down: false,
        }
    }

    fn down(id: SourceId) -> Self {
        Self {
            id,
            lines: Vec::new(),
            down: true,
        }
    }
}

impl PriceSource for FakeVenue {
    fn id(&self) -> SourceId {
        self.id
    }

    fn name(&self) -> &'static str {
        "fake venue"
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        match self.id {
            SourceId::Oanda => ocd::pricing::parse_line(line),
            SourceId::BybitLinear | SourceId::BybitSpot => ocd::bybit::parse_tick(line),
            _ => ocd::binance::parse_tick(line),
        }
    }

    fn connect(&self, _instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        let down = self.down;
        let lines = self.lines.clone();
        Box::pin(async move {
            if down {
                return Err("venue unreachable".to_owned());
            }
            let (sender, receiver) = mpsc::channel(8);
            tokio::spawn(async move {
                // Let the socket's `interest` land before the first tick, so
                // the test is not racing the ws loop.
                tokio::time::sleep(Duration::from_millis(150)).await;
                for line in lines {
                    if sender.send(Ok(line)).await.is_err() {
                        return;
                    }
                }
                // Stay open: the supervisor must not treat EOF as a tick.
                let _keep = sender;
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
            Ok(receiver)
        })
    }
}

async fn serve(state: AppState) -> SocketAddr {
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

// ── tests ─────────────────────────────────────────────────

#[tokio::test]
async fn a_tab_on_eurusd_gets_fx_ticks_through_the_oanda_source() {
    // 26.1: the OANDA supervisor is spawned by the same wiring as the crypto
    // ones, so an FX tab sees ticks and the alert engine sees crossings.
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state.interest().set_instruments(&[Instrument {
        market_hours: None,
        name: "EUR_USD".to_owned(),
        kind: "CURRENCY".to_owned(),
        display_name: "EUR/USD".to_owned(),
        display_precision: 5,
        quote_currency: String::new(),
        margin_rate: 0.05,
    }]);
    state.interest().set_base(["EURUSD".to_owned()]);

    let token = login(&state).await;
    let addr = serve(state.clone()).await;
    let mut socket = Socket::connect(addr, &token).await;
    socket
        .send_text(r#"{"t":"interest","symbols":["EURUSD"]}"#)
        .await;

    let supervisor = pricing(
        Box::new(FakeVenue::up(
            SourceId::Oanda,
            &[
                r#"{"type":"PRICE","time":"2024-01-01T00:00:00.123456789Z","instrument":"EUR_USD","bids":[{"price":"1.10000"}],"asks":[{"price":"1.10020"}]}"#,
            ],
        )),
        &state,
    );
    tokio::spawn(async move { supervisor.run().await });

    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("fx tick arrived");
        if message["t"] == "tick" {
            assert_eq!(message["symbol"], "EURUSD");
            assert_eq!(message["bid"], 1.1);
            assert_eq!(message["ask"], 1.1002);
            break;
        }
    }
}

#[tokio::test]
async fn a_tab_on_a_bybit_perp_gets_ticks_from_its_own_stream() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state
        .interest()
        .set_source_instruments(SourceId::BybitLinear, &[instrument("BTCUSDT")]);
    state.interest().set_base(["bybit:BTCUSDT.P".to_owned()]);

    let token = login(&state).await;
    let addr = serve(state.clone()).await;

    let mut socket = Socket::connect(addr, &token).await;
    socket
        .send_text(r#"{"t":"interest","symbols":["bybit:BTCUSDT.P"]}"#)
        .await;

    let supervisor = pricing(
        Box::new(FakeVenue::up(
            SourceId::BybitLinear,
            &[r#"{"s":"BTCUSDT","b":45885.4,"a":45885.5,"ts":1796564654}"#],
        )),
        &state,
    );
    tokio::spawn(async move { supervisor.run().await });

    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("tick arrived");
        if message["t"] == "tick" {
            assert_eq!(message["symbol"], "bybit:BTCUSDT.P");
            assert_eq!(message["bid"], 45885.4);
            assert_eq!(message["ts"], 1796564654);
            break;
        }
    }
}

#[tokio::test]
async fn a_halted_listing_cannot_join_stream_or_alerts() {
    // `TONUSDT` is `BREAK` in the captured Binance reply and `OMGUSDT` is
    // `SETTLING` in the captured futures one; neither may resolve.
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let source =
        ocd::binance::BinanceSource::spot().with_base(format!("http://{}", mock_venue().await));
    state.add_source(std::sync::Arc::new(source));
    let learned = state.sources().pop().expect("source");
    ocd::pricing::learn_instruments(
        learned.as_ref(),
        &state.interest(),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .await;

    assert!(state.interest().id_of("binance:BTCUSDT").is_some());
    assert!(
        state.interest().id_of("binance:TONUSDT").is_none(),
        "halted"
    );

    // An armed drawing on the halted symbol does not join the stream.
    sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
        .bind("oc_drawings_binance:TONUSDT")
        .bind(
            json!([{"id": "h1", "type": "horizontal", "price": 1.2, "alertEnabled": true}])
                .to_string(),
        )
        .execute(&state.pool)
        .await
        .expect("kv seed");
    ocd::alerts::Engine::load(state.clone(), vec![])
        .await
        .expect("engine");
    assert!(state.interest().all().is_empty(), "nothing subscribed");

    // A socket asking for it is ignored, exactly like an unknown symbol.
    let token = login(&state).await;
    let addr = serve(state.clone()).await;
    let mut socket = Socket::connect(addr, &token).await;
    socket
        .send_text(r#"{"t":"interest","symbols":["binance:TONUSDT"]}"#)
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(state.interest().all().is_empty());
}

#[tokio::test]
async fn a_closed_bybit_listing_is_absent_from_symbols_and_interest() {
    // Captured `instruments-info?symbol=FTTUSDT`: `Closed`, still in the reply.
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let base = format!("http://{}", mock_body(LINEAR_CLOSED).await);
    state.add_source(std::sync::Arc::new(
        ocd::bybit::BybitSource::linear().with_base(base),
    ));

    let learned = state.sources().pop().expect("source");
    ocd::pricing::learn_instruments(
        learned.as_ref(),
        &state.interest(),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .await;

    // `/api/symbols` omits it.
    let token = login(&state).await;
    let response = app(state.clone())
        .oneshot(request(Method::GET, "/api/symbols", None, &token))
        .await
        .expect("router");
    let symbols: Vec<Value> = body_json(response).await;
    assert!(
        symbols
            .iter()
            .all(|symbol| symbol["name"] != "bybit:FTTUSDT.P"),
        "{symbols:?}"
    );

    // And it cannot be subscribed.
    state.interest().add(&["bybit:FTTUSDT.P".to_owned()]);
    assert!(state.interest().all().is_empty());
}

#[tokio::test]
async fn symbols_name_their_source_and_route_candles() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let base = format!("http://{}", mock_venue().await);
    state.add_source(std::sync::Arc::new(
        ocd::binance::BinanceSource::spot().with_base(base.clone()),
    ));
    state.add_source(std::sync::Arc::new(
        ocd::bybit::BybitSource::linear().with_base(base),
    ));
    for source in state.sources() {
        ocd::pricing::learn_instruments(
            source.as_ref(),
            &state.interest(),
            Duration::from_millis(1),
            Duration::from_millis(5),
        )
        .await;
    }

    let token = login(&state).await;
    let response = app(state.clone())
        .oneshot(request(Method::GET, "/api/symbols", None, &token))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let symbols: Vec<Value> = body_json(response).await;

    let spot = symbols
        .iter()
        .find(|symbol| symbol["id"] == "binance:BTCUSDT")
        .expect("binance:BTCUSDT");
    assert_eq!(spot["source"], "binance");
    assert_eq!(spot["market"], "spot");
    assert_eq!(spot["displayName"], "BTC/USDT");

    let perp = symbols
        .iter()
        .find(|symbol| symbol["id"] == "bybit:BTCUSDT.P")
        .expect("bybit:BTCUSDT.P");
    assert_eq!(perp["source"], "bybit");
    assert_eq!(perp["market"], "perp");

    assert!(
        symbols
            .iter()
            .all(|symbol| symbol["id"] != "binance:TONUSDT"),
        "the halted spot listing is not served"
    );

    let response = app(state.clone())
        .oneshot(request(
            Method::GET,
            "/api/candles?symbol=bybit:BTCUSDT.P&timeframe=15m&limit=3",
            None,
            &token,
        ))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let candles: Vec<Value> = body_json(response).await;
    assert_eq!(candles.len(), 3);
    // The bybit reply is newest-first; the adapter contract is oldest-first.
    assert!(candles[0]["time"].as_i64() < candles[2]["time"].as_i64());
}

#[tokio::test]
async fn one_venue_down_does_not_stop_the_other() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state
        .interest()
        .set_source_instruments(SourceId::BinanceSpot, &[instrument("ETHUSDT")]);
    state
        .interest()
        .set_source_instruments(SourceId::BybitSpot, &[instrument("ETHUSDT")]);
    state
        .interest()
        .set_base(["binance:ETHUSDT".to_owned(), "bybit:ETHUSDT".to_owned()]);

    let mut events = state.subscribe();
    let token = login(&state).await;
    let addr = serve(state.clone()).await;
    let mut socket = Socket::connect(addr, &token).await;
    socket
        .send_text(r#"{"t":"interest","symbols":["binance:ETHUSDT","bybit:ETHUSDT"]}"#)
        .await;

    let binance = pricing(
        Box::new(FakeVenue::up(
            SourceId::BinanceSpot,
            &[r#"{"s":"ETHUSDT","b":"1424.3","a":"1424.31"}"#],
        )),
        &state,
    );
    let bybit = pricing(Box::new(FakeVenue::down(SourceId::BybitSpot)), &state);
    tokio::spawn(async move { binance.run().await });
    tokio::spawn(async move { bybit.run().await });

    // Both states are announced, one venue each.
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let event = timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("state event")
            .expect("channel open");
        if let ServerEvent::State { sources } = event {
            seen.push(sources);
        }
    }
    assert!(seen.iter().flatten().any(|(id, state)| {
        *id == SourceId::BinanceSpot && *state == ocd::pricing::LinkState::Connected
    }));
    assert!(seen.iter().flatten().any(|(id, state)| {
        *id == SourceId::BybitSpot && *state != ocd::pricing::LinkState::Connected
    }));

    // The live venue keeps delivering while the dead one retries.
    loop {
        let message = timeout(Duration::from_secs(5), socket.next_text())
            .await
            .expect("binance tick");
        if message["t"] == "tick" {
            assert_eq!(message["symbol"], "binance:ETHUSDT");
            break;
        }
    }
}

/// Collects what the alert engine handed to the notification channels.
#[derive(Default)]
struct Collected(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl ocd::notifier::Notifier for Collected {
    fn send<'a>(
        &'a self,
        notification: &'a ocd::notifier::Notification,
    ) -> ocd::notifier::SendFuture<'a> {
        let seen = self.0.clone();
        let symbol = notification.symbol.clone();
        Box::pin(async move {
            seen.lock().expect("seen").push(symbol);
            Ok(())
        })
    }
}

#[tokio::test]
async fn a_horizontal_alert_on_binance_ethusdt_reaches_the_notifier() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state
        .interest()
        .set_source_instruments(SourceId::BinanceSpot, &[instrument("ETHUSDT")]);
    sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
        .bind("oc_drawings_binance:ETHUSDT")
        .bind(
            json!([{
                "id": "h1",
                "type": "horizontal",
                "price": 1424.0,
                "alertEnabled": true,
            }])
            .to_string(),
        )
        .execute(&state.pool)
        .await
        .expect("kv seed");

    let collected = Collected::default();
    let seen = collected.0.clone();
    let mut engine = ocd::alerts::Engine::load(state.clone(), vec![std::sync::Arc::new(collected)])
        .await
        .expect("engine");

    // Arming the drawing subscribes its terminal id, not a bare `ETHUSDT`.
    assert_eq!(state.interest().all(), ["ETHUSDT"]);
    assert!(state.interest().id_of("binance:ETHUSDT").is_some());

    for (bid, ts) in [(1423.5, 1_000), (1424.5, 1_060)] {
        engine
            .handle(ServerEvent::Tick {
                instrument: "binance:ETHUSDT".to_owned(),
                bid,
                ask: bid,
                ts,
            })
            .await;
    }

    let mut delivered = Vec::new();
    for _ in 0..100 {
        delivered = seen.lock().expect("seen").clone();
        if !delivered.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(delivered, ["binance:ETHUSDT"]);
}

fn pricing(source: Box<dyn PriceSource>, state: &AppState) -> Pricing {
    Pricing::new(
        std::sync::Arc::from(source),
        state.clone(),
        Duration::from_secs(30),
        Backoff::new(Duration::from_millis(5), Duration::from_millis(20)),
    )
}

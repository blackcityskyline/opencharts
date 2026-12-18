//! The real stream code against local fake websocket servers
//! (docs/ROADMAP.md → 26.4, extended in 26.10).
//!
//! The `PriceSource` seam hid both the URL shape and the subscribe protocol;
//! these tests drive `BinanceStream::connect` and `BybitStream::connect`
//! against a server that records what actually went over the wire.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use ocd::{
    db,
    pricing::{Backoff, LinkState, PriceSource, Pricing},
    source::SourceId,
    AppState, ServerEvent,
};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{handshake::server::Request, Message},
};

/// Captures `tracing` output so a test can assert a warning was logged.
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

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A fake venue: records each handshake's path and every text frame the client
/// sends, answers with whatever `reply` returns, and remembers when the client
/// closed a connection.
struct FakeVenue {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    received: Arc<Mutex<Vec<String>>>,
    closed: Arc<Mutex<Vec<usize>>>,
    hands: Arc<AtomicUsize>,
}

impl FakeVenue {
    async fn start(reply: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self::start_with(Vec::new(), false, reply).await
    }

    /// `greeting` is sent right after the handshake (Binance subscribes in the
    /// URL, so its test server speaks first) and `close_after` emulates the
    /// 24 h disconnect.
    async fn start_with(
        greeting: Vec<String>,
        close_after: bool,
        reply: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let closed: Arc<Mutex<Vec<usize>>> = Arc::default();
        let hands = Arc::new(AtomicUsize::new(0));
        let reply = Arc::new(reply);
        let greeting = Arc::new(greeting);

        let paths = requests.clone();
        let texts = received.clone();
        let endings = closed.clone();
        let count = hands.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let index = count.fetch_add(1, Ordering::SeqCst);
                let paths = paths.clone();
                let texts = texts.clone();
                let endings = endings.clone();
                let reply = reply.clone();
                let greeting = greeting.clone();
                tokio::spawn(async move {
                    let mut socket =
                        match accept_hdr_async(stream, move |request: &Request, response| {
                            paths.lock().expect("paths").push(
                                request
                                    .uri()
                                    .path_and_query()
                                    .map(|value| value.as_str().to_owned())
                                    .unwrap_or_default(),
                            );
                            Ok(response)
                        })
                        .await
                        {
                            Ok(socket) => socket,
                            Err(_) => {
                                endings.lock().expect("closed").push(index);
                                return;
                            }
                        };
                    for line in greeting.iter() {
                        if socket
                            .send(Message::Text(line.clone().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    if close_after {
                        let _ = socket.close(None).await;
                    }
                    loop {
                        let Some(message) = socket.next().await else {
                            break;
                        };
                        let Ok(message) = message else { break };
                        match message {
                            Message::Close(_) => break,
                            Message::Text(text) => {
                                let text = text.to_string();
                                texts.lock().expect("texts").push(text.clone());
                                if let Some(answer) = reply(&text) {
                                    let _ = socket.send(Message::Text(answer.into())).await;
                                }
                            }
                            _ => {}
                        }
                    }
                    endings.lock().expect("closed").push(index);
                });
            }
        });

        Self {
            addr,
            requests,
            received,
            closed,
            hands,
        }
    }

    fn base(&self) -> String {
        format!("ws://{}", self.addr)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("paths").clone()
    }

    fn received(&self) -> Vec<String> {
        self.received.lock().expect("texts").clone()
    }

    /// One entry per connection the client closed, in accept order.
    fn closed(&self) -> Vec<usize> {
        self.closed.lock().expect("closed").clone()
    }

    fn hands(&self) -> usize {
        self.hands.load(Ordering::SeqCst)
    }
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let ok = tokio::time::timeout(Duration::from_secs(5), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(ok.is_ok(), "{what}");
}

fn symbols(count: usize, prefix: &str) -> Vec<String> {
    (0..count)
        .map(|index| format!("{prefix}{index:04}"))
        .collect()
}

/// `streams=...` of one handshake → how many streams it carried.
fn streams_in(request: &str) -> Vec<String> {
    let query = request.split_once("streams=").expect("streams= in URL").1;
    query.split('/').map(str::to_owned).collect()
}

#[tokio::test]
async fn binance_splits_more_than_two_hundred_streams_over_connections() {
    use ocd::binance::BinanceStream;

    let venue = FakeVenue::start(|_| None).await;
    let stream = BinanceStream::spot().with_base(venue.base());
    let feed = stream.connect(symbols(450, "SYM")).await.expect("connect");
    drop(feed);

    wait_for("three connections", || venue.requests().len() == 3).await;
    let mut per_connection: Vec<usize> = venue
        .requests()
        .iter()
        .map(|request| streams_in(request).len())
        .collect();
    per_connection.sort_unstable();
    assert_eq!(per_connection, [50, 200, 200]);
    let total: usize = venue.requests().iter().map(|r| streams_in(r).len()).sum();
    assert_eq!(total, 450);
}

#[tokio::test]
async fn bybit_subscribes_ten_args_per_message_and_warns_on_a_refused_ack() {
    use ocd::bybit::BybitStream;

    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let venue = FakeVenue::start(|text| {
        // First subscribe is refused, the rest are acknowledged.
        let refused = text.contains("SYM0000");
        Some(
            serde_json::json!({
                "success": !refused,
                "ret_msg": if refused { "error:invalid args" } else { "subscribe" },
                "conn_id": "test",
                "op": "subscribe",
            })
            .to_string(),
        )
    })
    .await;
    let stream = BybitStream::spot().with_base(venue.base());
    let _feed = stream.connect(symbols(35, "SYM")).await.expect("connect");

    wait_for("four subscribe messages", || {
        venue
            .received()
            .iter()
            .filter(|text| text.contains("\"op\":\"subscribe\""))
            .count()
            == 4
    })
    .await;

    let sizes: Vec<usize> = venue
        .received()
        .iter()
        .filter(|text| text.contains("\"op\":\"subscribe\""))
        .map(|text| {
            let value: serde_json::Value = serde_json::from_str(text).expect("json");
            value["args"].as_array().expect("args").len()
        })
        .collect();
    assert_eq!(sizes, [10, 10, 10, 5]);

    wait_for("the refused ack is logged", || {
        logs.text().contains("bybit subscribe refused")
    })
    .await;
    assert!(logs.text().contains("invalid args"), "{}", logs.text());
}

// ── 26.5: quiet Bybit streams ─────────────────────────────

async fn bybit_state(names: &[&str], base: &str) -> AppState {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let instruments: Vec<ocd::oanda::Instrument> = names
        .iter()
        .map(|name| ocd::oanda::Instrument {
            market_hours: None,
            name: (*name).to_owned(),
            kind: "CRYPTO".to_owned(),
            display_name: (*name).to_owned(),
            display_precision: 2,
            quote_currency: String::new(),
            margin_rate: 1.0,
        })
        .collect();
    state
        .interest()
        .set_source_instruments(SourceId::BybitSpot, &instruments);
    state.interest().set_base([base.to_owned()]);
    state
}

async fn wait_for_state(
    events: &mut tokio::sync::broadcast::Receiver<ServerEvent>,
    want: LinkState,
) {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("state event")
            .expect("channel open");
        if let ServerEvent::State { sources } = event {
            if sources
                .iter()
                .any(|(id, state)| *id == SourceId::BybitSpot && *state == want)
            {
                return;
            }
        }
    }
}

fn bybit_supervisor(
    stream: ocd::bybit::BybitStream,
    state: &AppState,
    heartbeat: Duration,
) -> Pricing {
    Pricing::new(
        Arc::new(stream),
        state.clone(),
        heartbeat,
        Backoff::new(Duration::from_millis(5), Duration::from_millis(20)),
    )
    .with_settle(Duration::from_millis(50))
}

#[tokio::test]
async fn a_set_change_closes_the_replaced_bybit_socket() {
    // No ticks, no pongs: the task used to sit on `socket.next()` and the
    // dropped feed went unnoticed, so the old socket lingered (26.5).
    let venue = FakeVenue::start(|_| None).await;
    let state = bybit_state(&["BTCUSDT", "ETHUSDT"], "bybit:BTCUSDT").await;
    let mut events = state.subscribe();

    let supervisor = bybit_supervisor(
        ocd::bybit::BybitStream::spot().with_base(venue.base()),
        &state,
        Duration::from_secs(30),
    );
    tokio::spawn(supervisor.run());

    wait_for_state(&mut events, LinkState::Connected).await;
    wait_for("the first connection", || venue.hands() == 1).await;

    state.interest().add(&["bybit:ETHUSDT".to_owned()]);

    wait_for("the old socket is closed", || venue.closed().contains(&0)).await;
    wait_for("the reconnect opens a second one", || venue.hands() >= 2).await;
}

#[tokio::test]
async fn bybit_pongs_keep_a_quiet_stream_alive() {
    // A quiet book only produces pongs; before 26.5 the task swallowed them,
    // the 30 s watchdog saw silence and reconnected in a loop.
    let venue = FakeVenue::start(|text| {
        text.contains("\"op\":\"ping\"")
            .then(|| r#"{"success":true,"ret_msg":"pong","conn_id":"test","op":"ping"}"#.to_owned())
    })
    .await;
    let state = bybit_state(&["BTCUSDT"], "bybit:BTCUSDT").await;
    let mut events = state.subscribe();

    let stream = ocd::bybit::BybitStream::spot()
        .with_base(venue.base())
        .with_ping_every(Duration::from_millis(50));
    let supervisor = bybit_supervisor(stream, &state, Duration::from_millis(300));
    tokio::spawn(supervisor.run());

    wait_for_state(&mut events, LinkState::Connected).await;
    // Four heartbeats' worth: without the pongs the supervisor would have
    // dropped and reconnected several times.
    tokio::time::sleep(Duration::from_millis(1_200)).await;

    assert_eq!(
        venue.hands(),
        1,
        "a quiet book with pongs needs no reconnect"
    );
    while let Ok(event) = events.try_recv() {
        if let ServerEvent::State { sources } = event {
            assert!(
                !sources
                    .iter()
                    .any(|(id, state)| *id == SourceId::BybitSpot
                        && *state == LinkState::Reconnecting),
                "reconnect announced for a quiet stream"
            );
        }
    }
}

// ── 26.10: the real connect() paths ──────────────────────

fn capture_logs(level: tracing::Level) -> (Logs, tracing::subscriber::DefaultGuard) {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(level)
        .finish();
    (logs, tracing::subscriber::set_default(subscriber))
}

#[tokio::test]
async fn binance_combined_url_carries_lowercase_streams_and_frames_become_ticks() {
    use ocd::binance::BinanceStream;

    let venue = FakeVenue::start_with(
        vec![
            r#"{"stream":"btcusdt@bookTicker","data":{"s":"BTCUSDT","b":"100.5","a":"100.6","B":"1","A":"1"}}"#
                .to_owned(),
        ],
        false,
        |_| None,
    )
    .await;
    let stream = BinanceStream::spot().with_base(venue.base());
    let mut feed = stream
        .connect(vec!["BTCUSDT".to_owned(), "ETHUSDT".to_owned()])
        .await
        .expect("connect");

    let line = feed.recv().await.expect("a line").expect("ok");
    let tick = stream.parse(&line).expect("a tick");
    assert_eq!(tick.instrument, "BTCUSDT");
    assert_eq!(tick.bid, 100.5);
    assert_eq!(tick.ask, 100.6);

    wait_for("one handshake", || venue.requests().len() == 1).await;
    assert_eq!(
        venue.requests()[0],
        "/stream?streams=btcusdt@bookTicker/ethusdt@bookTicker",
        "the combined stream names every symbol in lower case"
    );
}

#[tokio::test]
async fn a_server_close_ends_the_binance_feed_without_an_error() {
    use ocd::binance::BinanceStream;

    let (logs, _guard) = capture_logs(tracing::Level::WARN);
    let venue = FakeVenue::start_with(
        vec![
            r#"{"stream":"btcusdt@bookTicker","data":{"s":"BTCUSDT","b":"1.5","a":"1.6"}}"#
                .to_owned(),
        ],
        true,
        |_| None,
    )
    .await;
    let stream = BinanceStream::spot().with_base(venue.base());
    let mut feed = stream
        .connect(vec!["BTCUSDT".to_owned()])
        .await
        .expect("connect");

    assert!(feed.recv().await.expect("the greeting").is_ok());
    assert!(
        feed.recv().await.is_none(),
        "the 24 h server close ends the feed"
    );
    assert!(
        logs.text().is_empty(),
        "a normal close is not an error: {}",
        logs.text()
    );
}

#[tokio::test(start_paused = true)]
async fn bybit_pings_every_twenty_seconds_on_a_quiet_book() {
    use ocd::bybit::BybitStream;

    // The handshake needs real time; freeze it only once the stream is up.
    tokio::time::resume();
    let venue = FakeVenue::start(|_| None).await;
    let _feed = BybitStream::spot()
        .with_base(venue.base())
        .connect(vec!["BTCUSDT".to_owned()])
        .await
        .expect("connect");
    wait_for("the subscribe", || {
        venue
            .received()
            .iter()
            .any(|text| text.contains("\"op\":\"subscribe\""))
    })
    .await;
    assert!(
        !venue
            .received()
            .iter()
            .any(|text| text.contains("\"op\":\"ping\"")),
        "nothing is due yet"
    );

    // Twenty-one virtual seconds later the 20 s interval has fired; no ticks
    // and no pongs were involved, so the ping is the only thing keeping the
    // book alive. Real time is back on so the frame can reach the server.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(21)).await;
    tokio::time::resume();
    wait_for("a ping after 20 s", || {
        venue
            .received()
            .iter()
            .any(|text| text.contains("\"op\":\"ping\""))
    })
    .await;
    assert!(
        venue
            .received()
            .iter()
            .any(|text| text.contains("\"op\":\"ping\"")),
        "no ping after 20 virtual seconds: {:?}",
        venue.received()
    );
    assert_eq!(venue.hands(), 1, "a ping is not a reconnect");
}

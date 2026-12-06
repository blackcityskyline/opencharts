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
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let closed: Arc<Mutex<Vec<usize>>> = Arc::default();
        let hands = Arc::new(AtomicUsize::new(0));
        let reply = Arc::new(reply);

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
            name: (*name).to_owned(),
            kind: "CRYPTO".to_owned(),
            display_name: (*name).to_owned(),
            display_precision: 2,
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

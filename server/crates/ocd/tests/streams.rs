//! The real stream code against local fake websocket servers
//! (docs/ROADMAP.md → 26.4, extended in 26.10).
//!
//! The `PriceSource` seam hid both the URL shape and the subscribe protocol;
//! these tests drive `BinanceStream::connect` and `BybitStream::connect`
//! against a server that records what actually went over the wire.

use std::{
    io::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use ocd::pricing::PriceSource;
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
/// sends, and answers with whatever `reply` returns.
struct FakeVenue {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    received: Arc<Mutex<Vec<String>>>,
}

impl FakeVenue {
    async fn start(reply: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let reply = Arc::new(reply);

        let paths = requests.clone();
        let texts = received.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let paths = paths.clone();
                let texts = texts.clone();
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
                            Err(_) => return,
                        };
                    while let Some(Ok(message)) = socket.next().await {
                        let Message::Text(text) = message else {
                            continue;
                        };
                        let text = text.to_string();
                        texts.lock().expect("texts").push(text.clone());
                        if let Some(answer) = reply(&text) {
                            let _ = socket.send(Message::Text(answer.into())).await;
                        }
                    }
                });
            }
        });

        Self {
            addr,
            requests,
            received,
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

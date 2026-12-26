//! Binance spot REST: instruments (exchangeInfo) and klines
//! (docs/BACKEND.md → Market data, docs/ROADMAP.md → 25.3).
//!
//! Binance sends every number as a string and klines as positional arrays;
//! the parsing functions take the raw fixture text so the tests run against a
//! real captured reply (`server/fixtures/binance-spot-*.json`).

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub use crate::venue::decimals;
pub use oc_core::binance::{
    interval, parse_instruments, parse_klines, stream_url, symbols, BinanceMarket, PERP_BASE,
    PERP_STREAM, SPOT_BASE, SPOT_STREAM, TIMEFRAMES,
};

/// One `bookTicker` line (combined or raw) → a tick, stamped on arrival.
pub fn parse_tick(line: &str) -> Option<Tick> {
    oc_core::binance::parse_tick_at(line, crate::now_seconds())
}
use crate::{
    oanda::{Candle, CandleRequest, Instrument, Symbol},
    pricing::{self, BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId},
    venue::{RestClient, VenueFuture},
};

pub type BinanceClient = RestClient<BinanceMarket>;

impl RestClient<BinanceMarket> {
    pub fn spot() -> Self {
        Self::new(BinanceMarket::Spot, SourceId::BinanceSpot, SPOT_BASE)
    }

    pub fn perp() -> Self {
        Self::new(BinanceMarket::Perp, SourceId::BinancePerp, PERP_BASE)
    }

    pub async fn instruments(&self) -> Result<Vec<Instrument>, String> {
        let body = self.get(self.market.exchange_info_path()).await?;
        parse_instruments(&body, self.market)
    }

    pub async fn candles(&self, request: &CandleRequest) -> Result<Vec<Candle>, String> {
        let interval = interval(&request.timeframe)
            .ok_or_else(|| format!("binance: unsupported timeframe {}", request.timeframe))?;
        let count = request.limit.unwrap_or(500).clamp(1, 1_000);
        let mut query = format!(
            "{}?symbol={}&interval={interval}&limit={count}",
            self.market.klines_path(),
            request.instrument
        );
        // Both bounds make Binance return the OLDEST bars from `startTime`,
        // ignoring `limit`; anchor on the end so a chart window gets the
        // newest bars and `trim_candles` drops what is before `fromMs` (26.8).
        if let Some(to_ms) = request.to_ms {
            query.push_str(&format!("&endTime={to_ms}"));
        } else if let Some(from_ms) = request.from_ms {
            query.push_str(&format!("&startTime={from_ms}"));
        }
        let body = self.get(&query).await?;
        let candles = parse_klines(&body)?;
        Ok(crate::oanda::trim_candles(
            candles,
            request.from_ms,
            request.to_ms,
        ))
    }
}

/// Binance behind both traits: REST for symbols/candles, the websocket for
/// ticks. One value per market, so spot and perpetuals never share a stream.
pub type BinanceSource = RestClient<BinanceMarket>;

impl MarketSource for BinanceSource {
    fn id(&self) -> SourceId {
        self.source
    }

    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
        symbols(instruments, self.market)
    }

    fn accepts(&self, timeframe: &str) -> bool {
        interval(timeframe).is_some()
    }

    fn timeframes(&self) -> Vec<&'static str> {
        TIMEFRAMES.to_vec()
    }

    fn instruments(&self) -> VenueFuture<Vec<Instrument>> {
        let client = self.clone();
        Box::pin(async move { client.instruments().await })
    }

    fn candles(&self, request: CandleRequest) -> VenueFuture<Vec<Candle>> {
        let client = self.clone();
        Box::pin(async move { client.candles(&request).await })
    }

    fn stream(&self, symbols: Vec<String>) -> VenueFuture<LineFeed> {
        BinanceStream::new(self.market).connect(symbols)
    }
}

impl PriceSource for BinanceSource {
    fn id(&self) -> SourceId {
        self.source
    }

    fn name(&self) -> &'static str {
        crate::venue::label(self.source)
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        parse_tick(line)
    }

    fn connect(&self, instruments: Vec<String>) -> VenueFuture<LineFeed> {
        BinanceStream::new(self.market)
            .with_route(self.route.clone())
            .connect(instruments)
    }
}

/// Binance closes a connection that asks for more than this many streams, so
/// a bigger set is spread over several sockets (26.4).
pub const MAX_STREAMS_PER_CONNECTION: usize = 200;

/// Binance's combined `bookTicker` websocket.
pub struct BinanceStream {
    endpoint: String,
    market: BinanceMarket,
    route: crate::net::Route,
}

impl BinanceStream {
    pub fn spot() -> Self {
        Self::new(BinanceMarket::Spot)
    }

    pub fn perp() -> Self {
        Self::new(BinanceMarket::Perp)
    }

    fn new(market: BinanceMarket) -> Self {
        Self {
            endpoint: market.stream_base().to_owned(),
            market,
            route: crate::net::Route::direct(),
        }
    }

    /// Tests point this at a local mock.
    pub fn with_base(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    /// The socket leaves through the row's proxy (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.route = route;
        self
    }
}

impl PriceSource for BinanceStream {
    fn id(&self) -> SourceId {
        self.market.source_id()
    }

    fn name(&self) -> &'static str {
        crate::venue::label(self.market.source_id())
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        parse_tick(line)
    }

    fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        let endpoint = self.endpoint.clone();
        let route = self.route.clone();
        Box::pin(async move {
            let (sender, receiver) = mpsc::channel(256);
            for chunk in instruments.chunks(MAX_STREAMS_PER_CONNECTION) {
                let url = stream_url(&endpoint, chunk);
                let connect =
                    tokio::time::timeout(pricing::STREAM_CONNECT_TIMEOUT, route.websocket(&url));
                let socket = connect
                    .await
                    .map_err(|_| "Binance stream: no handshake in time".to_owned())?
                    .map_err(|error| format!("Binance stream: {error}"))?;
                let sender = sender.clone();
                tokio::spawn(pump(socket, sender));
            }
            drop(sender);
            Ok(receiver)
        })
    }
}

/// Drain one socket into the shared feed.
async fn pump(
    mut socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    sender: mpsc::Sender<Result<String, String>>,
) {
    while let Some(message) = socket.next().await {
        match message {
            Ok(Message::Text(text)) => {
                if sender.send(Ok(text.to_string())).await.is_err() {
                    break;
                }
            }
            // A server-side close (the 24 h limit) is normal: end the feed
            // quietly and let the supervisor reconnect.
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(error) => {
                let _ = sender.send(Err(error.to_string())).await;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KLINES: &str = include_str!("../../../fixtures/binance-spot-klines.json");

    #[tokio::test]
    async fn a_window_anchors_on_the_end_time() {
        use std::sync::{Arc, Mutex};

        use axum::{extract::State, routing::get, Router};

        #[derive(Clone, Default)]
        struct Seen(Arc<Mutex<Vec<String>>>);

        async fn reply(uri: axum::http::Uri, State(seen): State<Seen>) -> &'static str {
            seen.0
                .lock()
                .expect("seen")
                .push(uri.query().unwrap_or_default().to_owned());
            KLINES
        }

        let seen = Seen::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let router = Router::new().fallback(get(reply)).with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });

        let client = BinanceClient::spot().with_base(format!("http://{addr}"));
        client
            .candles(&CandleRequest {
                instrument: "BTCUSDT".to_owned(),
                timeframe: "15m".to_owned(),
                limit: Some(3),
                from_ms: Some(0),
                to_ms: Some(i64::MAX),
            })
            .await
            .expect("candles");

        let queries = seen.0.lock().expect("seen").clone();
        assert!(queries[0].contains("endTime="), "{}", queries[0]);
        assert!(
            !queries[0].contains("startTime="),
            "both bounds return the oldest bars: {}",
            queries[0]
        );
    }
    #[test]
    fn captured_book_ticker_lines_become_ticks() {
        let sample = include_str!("../../../fixtures/binance-spot-bookticker.json");
        let ticks: Vec<Tick> = sample.lines().filter_map(parse_tick).collect();
        assert_eq!(ticks.len(), 6);
        assert!(ticks.iter().any(|tick| tick.instrument == "BTCUSDT"));
        assert!(ticks.iter().any(|tick| tick.instrument == "ETHUSDT"));
        assert!(ticks
            .iter()
            .all(|tick| tick.bid > 0.0 && tick.ask > tick.bid));
    }
}

//! Bybit v5 REST: instruments and klines for spot and linear perpetuals
//! (docs/BACKEND.md → Market data, docs/ROADMAP.md → 25.6).
//!
//! Two quirks the fixtures pin: the instrument list is paged and klines
//! arrive **newest first**. Numbers are strings, as the API sends them.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

pub use crate::venue::decimals;
pub use oc_core::bybit::{
    ack_error, interval, parse_instruments, parse_klines, parse_page, symbols, tick_line,
    BybitMarket, ARGS_PER_SUBSCRIBE, BASE, INSTRUMENTS_PAGE, LINEAR_STREAM, SPOT_STREAM,
    TIMEFRAMES,
};

/// The merged ticker line → a tick, stamped on arrival when absent.
pub fn parse_tick(line: &str) -> Option<Tick> {
    oc_core::bybit::parse_tick_at(line, crate::now_seconds())
}

/// Last known bid/ask per symbol, keeping the public `feed` clock wrapper in `ocd`.
#[derive(Default)]
pub struct TickerMerger(oc_core::bybit::TickerMerger);

impl TickerMerger {
    /// One raw ticker line → a tick, or `None` for acks, pongs and incomplete books.
    pub fn feed(&mut self, line: &str) -> Option<Tick> {
        self.0.feed_at(line, crate::now_seconds())
    }
}
use crate::{
    oanda::{Candle, CandleRequest, Instrument, Symbol},
    pricing::{self, BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId},
    venue::{RestClient, VenueFuture},
};

/// Bybit drops a silent socket; ping well inside its window.
const PING_EVERY: Duration = Duration::from_secs(20);

pub type BybitClient = RestClient<BybitMarket>;

impl RestClient<BybitMarket> {
    pub fn spot() -> Self {
        Self::new(BybitMarket::Spot, SourceId::BybitSpot, BASE)
    }

    pub fn linear() -> Self {
        Self::new(BybitMarket::Linear, SourceId::BybitLinear, BASE)
    }

    pub async fn instruments(&self) -> Result<Vec<Instrument>, String> {
        // Paged: the default page is 500, so a bigger venue silently lost
        // half its list. Ask for the maximum and follow the cursor (26.6).
        let mut all = Vec::new();
        let mut cursor = String::new();
        loop {
            let mut path = format!(
                "/v5/market/instruments-info?category={}&limit={INSTRUMENTS_PAGE}",
                self.market.category()
            );
            if !cursor.is_empty() {
                path.push_str("&cursor=");
                path.push_str(&cursor);
            }
            let body = self.get(&path).await?;
            let (page, next) = parse_page(&body, self.market)?;
            all.extend(page);
            if next.is_empty() {
                return Ok(all);
            }
            cursor = next;
        }
    }

    pub async fn candles(&self, request: &CandleRequest) -> Result<Vec<Candle>, String> {
        let interval = interval(&request.timeframe)
            .ok_or_else(|| format!("bybit: unsupported timeframe {}", request.timeframe))?;
        let count = request.limit.unwrap_or(500).clamp(1, 1_000);
        let mut query = format!(
            "/v5/market/kline?category={}&symbol={}&interval={interval}&limit={count}",
            self.market.category(),
            request.instrument
        );
        if let Some(from_ms) = request.from_ms {
            query.push_str(&format!("&start={from_ms}"));
        }
        if let Some(to_ms) = request.to_ms {
            query.push_str(&format!("&end={to_ms}"));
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

/// Bybit behind both traits: REST for symbols/candles, the ticker socket for
/// ticks. One value per market.
pub type BybitSource = RestClient<BybitMarket>;

impl MarketSource for BybitSource {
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
        BybitStream::new(self.market).connect(symbols)
    }
}

impl PriceSource for BybitSource {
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
        BybitStream::new(self.market)
            .with_route(self.route.clone())
            .connect(instruments)
    }
}

/// Bybit's public ticker websocket, one socket per market.
pub struct BybitStream {
    endpoint: String,
    market: BybitMarket,
    ping_every: Duration,
    route: crate::net::Route,
}

impl BybitStream {
    pub fn spot() -> Self {
        Self::new(BybitMarket::Spot)
    }

    pub fn linear() -> Self {
        Self::new(BybitMarket::Linear)
    }

    fn new(market: BybitMarket) -> Self {
        Self {
            endpoint: market.stream_url().to_owned(),
            market,
            ping_every: PING_EVERY,
            route: crate::net::Route::direct(),
        }
    }

    /// The socket leaves through the row's proxy (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.route = route;
        self
    }

    /// Tests point this at a local mock.
    pub fn with_base(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    /// Tests shorten the 20 s ping so a quiet book is covered in seconds.
    pub fn with_ping_every(mut self, ping_every: Duration) -> Self {
        self.ping_every = ping_every;
        self
    }
}

impl PriceSource for BybitStream {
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
        let url = self.endpoint.clone();
        let market = self.market;
        let ping_every = self.ping_every;
        let route = self.route.clone();
        Box::pin(async move {
            let connect =
                tokio::time::timeout(pricing::STREAM_CONNECT_TIMEOUT, route.websocket(&url));
            let socket = connect
                .await
                .map_err(|_| "Bybit stream: no handshake in time".to_owned())?
                .map_err(|error| format!("Bybit stream: {error}"))?;
            let (sender, receiver) = mpsc::channel(256);
            tokio::spawn(async move {
                let mut socket = socket;
                let args: Vec<String> = instruments
                    .iter()
                    .map(|symbol| market.topic(symbol))
                    .collect();
                // One connection, several subscribe messages: Bybit refuses
                // more than ten args in one (26.4).
                for chunk in args.chunks(ARGS_PER_SUBSCRIBE) {
                    let subscribe =
                        serde_json::json!({"op": "subscribe", "args": chunk}).to_string();
                    if socket.send(Message::Text(subscribe.into())).await.is_err() {
                        return;
                    }
                }
                let mut merger = TickerMerger::default();
                let mut ping = tokio::time::interval(ping_every);
                ping.tick().await; // the first tick fires immediately
                loop {
                    tokio::select! {
                        // The supervisor dropped the feed (interest changed):
                        // close now instead of lingering until the next send.
                        _ = sender.closed() => {
                            let _ = socket.close(None).await;
                            break;
                        }
                        _ = ping.tick() => {
                            if socket.send(Message::Text(r#"{"op":"ping"}"#.into())).await.is_err() {
                                break;
                            }
                        }
                        message = socket.next() => match message {
                            Some(Ok(Message::Text(text))) => {
                                if let Some(reason) = ack_error(&text) {
                                    tracing::warn!(%reason, "bybit subscribe refused");
                                }
                                match merger.feed(&text) {
                                    Some(tick) => {
                                        if sender.send(Ok(tick_line(&tick))).await.is_err() {
                                            break;
                                        }
                                    }
                                    // Pongs and acks carry no price, but they do
                                    // prove the socket is alive: the supervisor
                                    // counts any line as liveness (26.5).
                                    None => {
                                        if sender.send(Ok(text.to_string())).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Err(error)) => {
                                let _ = sender.send(Err(error.to_string())).await;
                                break;
                            }
                            _ => {}
                        },
                    }
                }
            });
            Ok(receiver)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE1: &str = include_str!("../../../fixtures/bybit-linear-page1.json");
    const PAGE2: &str = include_str!("../../../fixtures/bybit-linear-page2.json");

    #[tokio::test]
    async fn instruments_follow_the_page_cursor() {
        use std::sync::{Arc, Mutex};

        use axum::{extract::State, routing::get, Router};

        #[derive(Clone, Default)]
        struct Seen(Arc<Mutex<Vec<String>>>);

        async fn reply(uri: axum::http::Uri, State(seen): State<Seen>) -> &'static str {
            let query = uri.query().unwrap_or_default().to_owned();
            let page = if query.contains("cursor=") {
                PAGE2
            } else {
                PAGE1
            };
            seen.0.lock().expect("seen").push(query);
            page
        }

        let seen = Seen::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let router = Router::new().fallback(get(reply)).with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });

        let client = BybitClient::linear().with_base(format!("http://{addr}"));
        let instruments = client.instruments().await.expect("list");
        let names: Vec<&str> = instruments
            .iter()
            .map(|instrument| instrument.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["0GUSDT", "1000000BABYDOGEUSDT", "MAGSUSDT", "MANAUSDT"]
        );

        let queries = seen.0.lock().expect("seen").clone();
        assert_eq!(queries.len(), 2, "one request per page");
        assert!(queries[0].contains("limit=1000") && !queries[0].contains("cursor="));
        assert!(
            queries[1].contains("cursor=first%3D0GUSDT"),
            "second request carries the captured cursor: {}",
            queries[1]
        );
    }
}

//! Binance spot REST: instruments (exchangeInfo) and klines
//! (docs/BACKEND.md → Market data, docs/ROADMAP.md → 25.3).
//!
//! Binance sends every number as a string and klines as positional arrays;
//! the parsing functions take the raw fixture text so the tests run against a
//! real captured reply (`server/fixtures/binance-spot-*.json`).

use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::{
    oanda::{Candle, CandleRequest, Instrument, Symbol},
    pricing::{self, BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId},
};

pub const SPOT_BASE: &str = "https://api.binance.com";
pub const SPOT_STREAM: &str = "wss://stream.binance.com:9443";
pub const PERP_BASE: &str = "https://fapi.binance.com";
pub const PERP_STREAM: &str = "wss://fstream.binance.com";

/// Spot and USDⓈ-M perpetuals: separate hosts, paths and symbol suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinanceMarket {
    Spot,
    Perp,
}

impl BinanceMarket {
    fn rest_base(self) -> &'static str {
        match self {
            Self::Spot => SPOT_BASE,
            Self::Perp => PERP_BASE,
        }
    }

    fn stream_base(self) -> &'static str {
        match self {
            Self::Spot => SPOT_STREAM,
            Self::Perp => PERP_STREAM,
        }
    }

    fn exchange_info_path(self) -> &'static str {
        match self {
            Self::Spot => "/api/v3/exchangeInfo",
            Self::Perp => "/fapi/v1/exchangeInfo",
        }
    }

    fn klines_path(self) -> &'static str {
        match self {
            Self::Spot => "/api/v3/klines",
            Self::Perp => "/fapi/v1/klines",
        }
    }

    /// Perpetual ids carry `.P` (`binance:BTCUSDT.P`).
    fn suffix(self) -> &'static str {
        match self {
            Self::Spot => "",
            Self::Perp => ".P",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Spot => "Binance spot",
            Self::Perp => "Binance perp",
        }
    }

    fn source_id(self) -> SourceId {
        match self {
            Self::Spot => SourceId::BinanceSpot,
            Self::Perp => SourceId::BinancePerp,
        }
    }
}

/// Chart ids Binance serves, in chart order (26.8).
pub const TIMEFRAMES: [&str; 15] = [
    "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1d", "3d", "1w", "1M",
];

/// Chart id or OANDA name → the interval Binance accepts.
pub fn interval(timeframe: &str) -> Option<&'static str> {
    Some(match timeframe {
        "1m" | "M1" => "1m",
        "3m" | "M3" => "3m",
        "5m" | "M5" => "5m",
        "15m" | "M15" => "15m",
        "30m" | "M30" => "30m",
        "1h" | "H1" => "1h",
        "2h" | "H2" => "2h",
        "4h" | "H4" => "4h",
        "6h" | "H6" => "6h",
        "8h" | "H8" => "8h",
        "12h" | "H12" => "12h",
        "1d" | "D" => "1d",
        "3d" | "D3" => "3d",
        "1w" | "W" => "1w",
        "1M" => "1M",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
struct ExchangeInfo {
    symbols: Vec<RawSymbol>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSymbol {
    symbol: String,
    status: String,
    base_asset: String,
    quote_asset: String,
    /// Only the futures endpoint sends these. Spot has one kind of symbol.
    #[serde(default)]
    contract_type: Option<String>,
    #[serde(default)]
    underlying_type: Option<String>,
    filters: Vec<RawFilter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFilter {
    filter_type: String,
    #[serde(default)]
    tick_size: String,
}

/// Decimal places in Binance's fixed-point string (`0.01000000` → 2).
pub fn decimals(tick_size: &str) -> u32 {
    let trimmed = tick_size.trim_end_matches('0');
    trimmed
        .split_once('.')
        .map(|(_, fraction)| fraction.len() as u32)
        .unwrap_or(0)
}

/// Whether the terminal can use this listing (26.6): futures answer with
/// dated contracts (`BTCUSDT_261225`), TradiFi perps on equities and metals,
/// and index tokens; only coin-margined perpetuals belong in the Crypto list.
fn tradable(symbol: &RawSymbol, market: BinanceMarket) -> bool {
    symbol.status == "TRADING"
        && match market {
            BinanceMarket::Spot => true,
            BinanceMarket::Perp => {
                symbol.contract_type.as_deref() == Some("PERPETUAL")
                    && symbol.underlying_type.as_deref() == Some("COIN")
            }
        }
}

fn parse_instruments(body: &str, market: BinanceMarket) -> Result<Vec<Instrument>, String> {
    let info: ExchangeInfo =
        serde_json::from_str(body).map_err(|error| format!("binance exchangeInfo: {error}"))?;
    Ok(info
        .symbols
        .into_iter()
        .filter(|symbol| tradable(symbol, market))
        .map(|symbol| Instrument {
            name: symbol.symbol,
            kind: "CRYPTO".to_owned(),
            display_name: format!("{}/{}", symbol.base_asset, symbol.quote_asset),
            display_precision: symbol
                .filters
                .iter()
                .find(|filter| filter.filter_type == "PRICE_FILTER")
                .map(|filter| decimals(&filter.tick_size))
                .unwrap_or(8),
            quote_currency: symbol.quote_asset,
            margin_rate: 1.0,
        })
        .collect())
}

/// The terminal `Symbol` for a Binance instrument.
pub fn symbols(instruments: &[Instrument], market: BinanceMarket) -> Vec<Symbol> {
    let mut symbols: Vec<Symbol> = instruments
        .iter()
        .map(|instrument| {
            let tick = 10f64.powi(-(instrument.display_precision as i32));
            Symbol {
                id: format!("binance:{}{}", instrument.name, market.suffix()),
                name: format!("binance:{}{}", instrument.name, market.suffix()),
                display_name: Some(instrument.display_name.clone()),
                category: "CRYPTO".to_owned(),
                contract_size: 1.0,
                tick_size: tick,
                tick_value: tick,
                margin_percent: 100.0,
                max_leverage: 1.0,
                commission: 0.0,
                swap_long: 0.0,
                swap_short: 0.0,
                trading_hours_start: None,
                trading_hours_end: None,
                is_active: true,
                source: market.source_id().venue().to_owned(),
                market: market.source_id().market().to_owned(),
                // ponytail: the LOT_SIZE filter is not parsed yet; the
                // terminal default stands in (57.3 fills cTrader's own grid).
                lot_step: 0.0,
                min_lot: 0.0,
                max_lot: 0.0,
                min_stop: 0.0,
            }
        })
        .collect();
    symbols.sort_by(|a, b| a.name.cmp(&b.name));
    symbols
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

/// `[openTime, open, high, low, close, volume, …]`, oldest first.
fn parse_klines(body: &str) -> Result<Vec<Candle>, String> {
    let rows: Vec<Vec<Value>> =
        serde_json::from_str(body).map_err(|error| format!("binance klines: {error}"))?;
    rows.iter()
        .map(|row| {
            let time = row
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "kline time".to_owned())?;
            let price = |index: usize| {
                row.get(index)
                    .and_then(number)
                    .ok_or_else(|| "kline price".to_owned())
            };
            Ok(Candle {
                time: time.div_euclid(1_000),
                open: price(1)?,
                high: price(2)?,
                low: price(3)?,
                close: price(4)?,
                // `Candle.volume` is an integer (OANDA sends whole units).
                volume: price(5)? as i64,
            })
        })
        .collect()
}

pub struct BinanceClient {
    http: reqwest::Client,
    base: String,
    market: BinanceMarket,
    route: crate::net::Route,
}

impl BinanceClient {
    pub fn spot() -> Self {
        Self::new(BinanceMarket::Spot)
    }

    pub fn perp() -> Self {
        Self::new(BinanceMarket::Perp)
    }

    fn new(market: BinanceMarket) -> Self {
        Self {
            http: crate::net::Route::direct().http(crate::net::ClientKind::Rest),
            base: market.rest_base().to_owned(),
            market,
            route: crate::net::Route::direct(),
        }
    }

    /// Where this client leaves from (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self.route = route;
        self
    }

    /// Tests point this at a mock instead of the real host.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    async fn get(&self, path: &str) -> Result<String, String> {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .map_err(|error| format!("binance: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("binance {status}: {body}"));
        }
        response
            .text()
            .await
            .map_err(|error| format!("binance: {error}"))
    }

    pub async fn instruments(&self) -> Result<Vec<Instrument>, String> {
        let body = self.get(self.market.exchange_info_path()).await?;
        parse_instruments(&body, self.market)
    }

    pub async fn symbols(&self) -> Result<Vec<Symbol>, String> {
        Ok(symbols(&self.instruments().await?, self.market))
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
pub struct BinanceSource {
    market: BinanceMarket,
    base: String,
    route: crate::net::Route,
}

impl BinanceSource {
    pub fn spot() -> Self {
        Self::new(BinanceMarket::Spot)
    }

    pub fn perp() -> Self {
        Self::new(BinanceMarket::Perp)
    }

    fn new(market: BinanceMarket) -> Self {
        Self {
            market,
            base: market.rest_base().to_owned(),
            route: crate::net::Route::direct(),
        }
    }

    /// Tests point the REST client at a mock that serves a captured reply.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    /// The proxy row behind this venue (66.2).
    pub fn with_route(mut self, route: crate::net::Route) -> Self {
        self.route = route;
        self
    }

    fn client(&self) -> BinanceClient {
        BinanceClient::new(self.market)
            .with_base(self.base.clone())
            .with_route(self.route.clone())
    }
}

impl MarketSource for BinanceSource {
    fn id(&self) -> SourceId {
        self.market.source_id()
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

    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
        let client = self.client();
        Box::pin(async move { client.instruments().await })
    }

    fn candles(&self, request: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
        let client = self.client();
        Box::pin(async move { client.candles(&request).await })
    }

    fn stream(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        BinanceStream::new(self.market).connect(symbols)
    }
}

impl PriceSource for BinanceSource {
    fn id(&self) -> SourceId {
        self.market.source_id()
    }

    fn name(&self) -> &'static str {
        self.market.label()
    }

    fn parse(&self, line: &str) -> Option<Tick> {
        parse_tick(line)
    }

    fn connect(&self, instruments: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        BinanceStream::new(self.market)
            .with_route(self.route.clone())
            .connect(instruments)
    }
}

/// Binance closes a connection that asks for more than this many streams, so
/// a bigger set is spread over several sockets (26.4).
pub const MAX_STREAMS_PER_CONNECTION: usize = 200;

/// Combined-stream URL: one socket for a chunk of symbols.
pub fn stream_url(endpoint: &str, instruments: &[String]) -> String {
    let streams: Vec<String> = instruments
        .iter()
        .map(|symbol| format!("{}@bookTicker", symbol.to_ascii_lowercase()))
        .collect();
    format!("{endpoint}/stream?streams={}", streams.join("/"))
}

/// One `bookTicker` line (combined or raw) → a tick.
///
/// Spot bookTicker carries no event time, so the tick is stamped on arrival.
pub fn parse_tick(line: &str) -> Option<Tick> {
    let value: Value = serde_json::from_str(line).ok()?;
    let data = value.get("data").unwrap_or(&value);
    let instrument = data.get("s")?.as_str()?.to_owned();
    let bid = data.get("b")?.as_str()?.parse().ok()?;
    let ask = data.get("a")?.as_str()?.parse().ok()?;
    Some(Tick {
        instrument,
        bid,
        ask,
        ts: crate::now_seconds(),
    })
}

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
        self.market.label()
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

    const EXCHANGE_INFO: &str = include_str!("../../../fixtures/binance-spot-exchangeinfo.json");
    const KLINES: &str = include_str!("../../../fixtures/binance-spot-klines.json");

    #[test]
    fn exchange_info_becomes_crypto_instruments() {
        let instruments = parse_instruments(EXCHANGE_INFO, BinanceMarket::Spot).expect("parse");
        // The captured reply has TONUSDT halted (`BREAK`): not tradable.
        assert_eq!(instruments.len(), 3);
        assert!(instruments
            .iter()
            .all(|instrument| instrument.name != "TONUSDT"));
        let btc = instruments
            .iter()
            .find(|instrument| instrument.name == "BTCUSDT")
            .expect("BTCUSDT");
        assert_eq!(btc.kind, "CRYPTO");
        assert_eq!(btc.display_name, "BTC/USDT");
        assert_eq!(btc.display_precision, 2);
    }

    #[test]
    fn klines_parse_from_the_captured_reply() {
        let candles = parse_klines(KLINES).expect("parse");
        assert_eq!(candles.len(), 3);
        assert_eq!(candles[0].time, 1_796_561_100);
        assert_eq!(candles[0].open, 47_168.51);
        assert_eq!(candles[0].close, 46_494.4);
        assert!(candles[0].time < candles[1].time);
    }

    #[test]
    fn terminal_symbols_carry_the_venue_prefix() {
        let instruments = parse_instruments(EXCHANGE_INFO, BinanceMarket::Spot).expect("parse");
        let symbols = symbols(&instruments, BinanceMarket::Spot);
        let btc = symbols
            .iter()
            .find(|symbol| symbol.name == "binance:BTCUSDT")
            .expect("binance:BTCUSDT");
        assert_eq!(btc.category, "CRYPTO");
        assert_eq!(btc.display_name.as_deref(), Some("BTC/USDT"));
        assert_eq!(btc.tick_size, 0.01);
    }

    #[test]
    fn every_chart_timeframe_maps_and_none_left_over() {
        for id in TIMEFRAMES {
            assert!(interval(id).is_some(), "{id}");
        }
        // Binance serves the two the roadmap called out; OANDA has no 3m.
        assert_eq!(interval("3m"), Some("3m"));
        assert_eq!(interval("2h"), Some("2h"));
        assert_eq!(interval("8h"), Some("8h"));
    }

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
    fn the_combined_url_lists_every_symbol() {
        let url = stream_url(SPOT_STREAM, &["BTCUSDT".to_owned(), "ethusdt".to_owned()]);
        assert_eq!(
            url,
            "wss://stream.binance.com:9443/stream?streams=btcusdt@bookTicker/ethusdt@bookTicker"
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

    const PERP_INFO: &str = include_str!("../../../fixtures/binance-perp-exchangeinfo.json");
    const PERP_KLINES: &str = include_str!("../../../fixtures/binance-perp-klines.json");
    const PERP_TICKERS: &str = include_str!("../../../fixtures/binance-perp-bookticker.json");

    #[test]
    fn perp_exchange_info_lists_only_trading_contracts() {
        let instruments = parse_instruments(PERP_INFO, BinanceMarket::Perp).expect("parse");
        assert!(instruments.len() > 100);
        assert!(instruments
            .iter()
            .any(|instrument| instrument.name == "BTCUSDT"));
        // Halted, pending and settling listings are all out.
        for name in ["OMGUSDT", "GAIBUSDT"] {
            assert!(
                instruments.iter().all(|instrument| instrument.name != name),
                "{name}"
            );
        }
        // Dated contracts and TradiFi perps are `TRADING` but not Crypto:
        // `BTCUSDT_261225` is `CURRENT_QUARTER`, `NUUSDT` is a
        // `TRADIFI_PERPETUAL` on an equity, `XAUUSDT` is a metal.
        for name in [
            "BTCUSDT_261225",
            "BTCUSDT_270326",
            "NUUSDT",
            "XAUUSDT",
            "TSLAUSDT",
            "DEFIUSDT",
        ] {
            assert!(
                instruments.iter().all(|instrument| instrument.name != name),
                "{name}"
            );
        }
    }

    #[test]
    fn perp_symbols_carry_the_perpetual_suffix() {
        let instruments = parse_instruments(PERP_INFO, BinanceMarket::Perp).expect("parse");
        let symbols = symbols(&instruments, BinanceMarket::Perp);
        let btc = symbols
            .iter()
            .find(|symbol| symbol.name == "binance:BTCUSDT.P")
            .expect("binance:BTCUSDT.P");
        assert_eq!(btc.category, "CRYPTO");
        assert_eq!(btc.display_name.as_deref(), Some("BTC/USDT"));
    }

    #[test]
    fn perp_klines_and_book_tickers_parse() {
        let candles = parse_klines(PERP_KLINES).expect("parse");
        assert_eq!(candles.len(), 3);
        assert_eq!(candles[0].time, 1_796_562_000);
        assert!(candles[0].open > 0.0);

        let ticks: Vec<Tick> = PERP_TICKERS.lines().filter_map(parse_tick).collect();
        assert_eq!(ticks.len(), 6);
        assert!(ticks.iter().any(|tick| tick.instrument == "BTCUSDT"));
        assert!(ticks
            .iter()
            .all(|tick| tick.bid > 0.0 && tick.ask > tick.bid));
    }

    #[test]
    fn intervals_accept_both_spellings() {
        assert_eq!(interval("15m"), Some("15m"));
        assert_eq!(interval("M15"), Some("15m"));
        assert_eq!(interval("3h"), None);
    }
}

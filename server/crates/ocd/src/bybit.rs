//! Bybit v5 REST: instruments and klines for spot and linear perpetuals
//! (docs/BACKEND.md → Market data, docs/ROADMAP.md → 25.6).
//!
//! Two quirks the fixtures pin: the instrument list is paged and klines
//! arrive **newest first**. Numbers are strings, as the API sends them.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::{
    oanda::{Candle, CandleRequest, Instrument, Symbol},
    pricing::{self, BoxFuture, LineFeed, PriceSource, Tick},
    source::{MarketSource, SourceId},
};

pub const BASE: &str = "https://api.bybit.com";
pub const SPOT_STREAM: &str = "wss://stream.bybit.com/v5/public/spot";
pub const LINEAR_STREAM: &str = "wss://stream.bybit.com/v5/public/linear";

/// Bybit drops a silent socket; ping well inside its window.
const PING_EVERY: Duration = Duration::from_secs(20);

/// The largest page `instruments-info` serves; the default is 500 (26.6).
const INSTRUMENTS_PAGE: usize = 1_000;

/// Bybit calls perpetuals "linear"; the terminal calls them perps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BybitMarket {
    Spot,
    Linear,
}

impl BybitMarket {
    fn category(self) -> &'static str {
        match self {
            Self::Spot => "spot",
            Self::Linear => "linear",
        }
    }

    /// Perpetual ids carry `.P` (`bybit:BTCUSDT.P`).
    fn suffix(self) -> &'static str {
        match self {
            Self::Spot => "",
            Self::Linear => ".P",
        }
    }

    /// Spot tickers carry no bid/ask, so spot subscribes to level 1 of the
    /// book; linear tickers do carry `bid1Price`/`ask1Price`.
    fn topic(self, symbol: &str) -> String {
        match self {
            Self::Spot => format!("orderbook.1.{symbol}"),
            Self::Linear => format!("tickers.{symbol}"),
        }
    }

    fn stream_url(self) -> &'static str {
        match self {
            Self::Spot => SPOT_STREAM,
            Self::Linear => LINEAR_STREAM,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Spot => "Bybit spot",
            Self::Linear => "Bybit linear",
        }
    }

    fn source_id(self) -> SourceId {
        match self {
            Self::Spot => SourceId::BybitSpot,
            Self::Linear => SourceId::BybitLinear,
        }
    }
}

/// Chart ids Bybit serves, in chart order (26.8).
pub const TIMEFRAMES: [&str; 13] = [
    "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "12h", "1d", "1w", "1M",
];

/// Chart id or OANDA name → the Bybit `interval` value.
pub fn interval(timeframe: &str) -> Option<&'static str> {
    Some(match timeframe {
        "1m" | "M1" => "1",
        "3m" | "M3" => "3",
        "5m" | "M5" => "5",
        "15m" | "M15" => "15",
        "30m" | "M30" => "30",
        "1h" | "H1" => "60",
        "2h" | "H2" => "120",
        "4h" | "H4" => "240",
        "6h" | "H6" => "360",
        "12h" | "H12" => "720",
        "1d" | "D" => "D",
        "1w" | "W" => "W",
        "1M" => "M",
        _ => return None,
    })
}

/// Decimal places in Bybit's fixed-point string (`0.10` → 1).
pub fn decimals(tick_size: &str) -> u32 {
    let trimmed = tick_size.trim_end_matches('0');
    trimmed
        .split_once('.')
        .map(|(_, fraction)| fraction.len() as u32)
        .unwrap_or(0)
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(rename = "retCode")]
    ret_code: i64,
    #[serde(rename = "retMsg", default)]
    ret_msg: String,
    result: Option<T>,
}

#[derive(Debug, Deserialize)]
struct Instruments {
    list: Vec<RawInstrument>,
    #[serde(rename = "nextPageCursor", default)]
    next_page_cursor: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawInstrument {
    symbol: String,
    status: String,
    base_coin: String,
    quote_coin: String,
    /// Absent on spot, `LinearPerpetual`/`LinearFutures` on linear.
    #[serde(default)]
    contract_type: Option<String>,
    price_filter: RawPriceFilter,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPriceFilter {
    tick_size: String,
}

/// Whether the terminal can use this listing (26.6): linear answers with
/// dated `LinearFutures` and USDC-margined contracts; the Crypto list is
/// USDT perpetuals only.
fn tradable(instrument: &RawInstrument, market: BybitMarket) -> bool {
    instrument.status == "Trading"
        && match market {
            BybitMarket::Spot => true,
            BybitMarket::Linear => {
                instrument.contract_type.as_deref() == Some("LinearPerpetual")
                    && instrument.quote_coin == "USDT"
            }
        }
}

/// One `instruments-info` page: the tradable instruments and the cursor for
/// the next one (empty on the last page).
fn parse_page(body: &str, market: BybitMarket) -> Result<(Vec<Instrument>, String), String> {
    let envelope: Envelope<Instruments> =
        serde_json::from_str(body).map_err(|error| format!("bybit instruments: {error}"))?;
    if envelope.ret_code != 0 {
        return Err(format!("bybit {}: {}", envelope.ret_code, envelope.ret_msg));
    }
    let Some(instruments) = envelope.result else {
        return Ok((Vec::new(), String::new()));
    };
    let parsed = instruments
        .list
        .into_iter()
        .filter(|instrument| tradable(instrument, market))
        .map(|instrument| Instrument {
            name: instrument.symbol,
            kind: "CRYPTO".to_owned(),
            display_name: format!("{}/{}", instrument.base_coin, instrument.quote_coin),
            display_precision: decimals(&instrument.price_filter.tick_size),
            quote_currency: instrument.quote_coin,
            margin_rate: 1.0,
        })
        .collect();
    Ok((parsed, instruments.next_page_cursor))
}

#[cfg(test)]
fn parse_instruments(body: &str, market: BybitMarket) -> Result<Vec<Instrument>, String> {
    parse_page(body, market).map(|(instruments, _)| instruments)
}

/// The terminal `Symbol` for a Bybit instrument.
pub fn symbols(instruments: &[Instrument], market: BybitMarket) -> Vec<Symbol> {
    let mut symbols: Vec<Symbol> = instruments
        .iter()
        .map(|instrument| {
            let tick = 10f64.powi(-(instrument.display_precision as i32));
            let id = format!("bybit:{}{}", instrument.name, market.suffix());
            Symbol {
                id: id.clone(),
                name: id,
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

#[derive(Debug, Deserialize)]
struct Klines {
    /// Newest first, `[start, open, high, low, close, volume, turnover]`.
    list: Vec<Vec<Value>>,
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn parse_klines(body: &str) -> Result<Vec<Candle>, String> {
    let envelope: Envelope<Klines> =
        serde_json::from_str(body).map_err(|error| format!("bybit kline: {error}"))?;
    if envelope.ret_code != 0 {
        return Err(format!("bybit {}: {}", envelope.ret_code, envelope.ret_msg));
    }
    let Some(klines) = envelope.result else {
        return Ok(Vec::new());
    };
    let mut candles = klines
        .list
        .iter()
        .map(|row| -> Result<Candle, String> {
            // Bybit sends the start time as a string too.
            let time = row
                .first()
                .and_then(number)
                .map(|millis| millis as i64)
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
                volume: price(5)? as i64,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    candles.reverse(); // the API is newest first, the adapter contract oldest first
    Ok(candles)
}

pub struct BybitClient {
    http: reqwest::Client,
    base: String,
    market: BybitMarket,
    route: crate::net::Route,
}

impl BybitClient {
    pub fn spot() -> Self {
        Self::new(BybitMarket::Spot)
    }

    pub fn linear() -> Self {
        Self::new(BybitMarket::Linear)
    }

    fn new(market: BybitMarket) -> Self {
        Self {
            http: crate::net::Route::direct().http(crate::net::ClientKind::Rest),
            base: BASE.to_owned(),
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
            .map_err(|error| format!("bybit: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("bybit {status}: {body}"));
        }
        response
            .text()
            .await
            .map_err(|error| format!("bybit: {error}"))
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

    pub async fn symbols(&self) -> Result<Vec<Symbol>, String> {
        Ok(symbols(&self.instruments().await?, self.market))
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
pub struct BybitSource {
    market: BybitMarket,
    base: String,
    route: crate::net::Route,
}

impl BybitSource {
    pub fn spot() -> Self {
        Self::new(BybitMarket::Spot)
    }

    pub fn linear() -> Self {
        Self::new(BybitMarket::Linear)
    }

    fn new(market: BybitMarket) -> Self {
        Self {
            market,
            base: BASE.to_owned(),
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

    fn client(&self) -> BybitClient {
        BybitClient::new(self.market)
            .with_base(self.base.clone())
            .with_route(self.route.clone())
    }
}

impl MarketSource for BybitSource {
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
        BybitStream::new(self.market).connect(symbols)
    }
}

impl PriceSource for BybitSource {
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
        BybitStream::new(self.market)
            .with_route(self.route.clone())
            .connect(instruments)
    }
}

/// Best price of a one-level book array (`[[price, size]]`).
fn best_level(levels: Option<&Value>) -> Option<f64> {
    let level = levels?.as_array()?.first()?;
    level.as_array()?.first().and_then(number)
}

/// Last known bid/ask per symbol. Linear deltas carry only the changed
/// fields, so a tick is emitted only once both sides are known (25.7).
#[derive(Default)]
pub struct TickerMerger {
    books: HashMap<String, (f64, f64)>,
}

impl TickerMerger {
    /// One raw ticker line → a tick, or `None` for acks, pongs and deltas
    /// that do not complete a book yet.
    pub fn feed(&mut self, line: &str) -> Option<Tick> {
        let value: Value = serde_json::from_str(line).ok()?;
        let data = value.get("data")?;
        let symbol = data
            .get("symbol")
            .or_else(|| data.get("s"))?
            .as_str()?
            .to_owned();
        let book = self.books.entry(symbol.clone()).or_insert((0.0, 0.0));
        let bid = data
            .get("bid1Price")
            .and_then(number)
            .or_else(|| best_level(data.get("b")));
        let ask = data
            .get("ask1Price")
            .and_then(number)
            .or_else(|| best_level(data.get("a")));
        if let Some(bid) = bid {
            book.0 = bid;
        }
        if let Some(ask) = ask {
            book.1 = ask;
        }
        if book.0 <= 0.0 || book.1 <= 0.0 {
            return None;
        }
        let ts = value
            .get("ts")
            .and_then(number)
            .map(|millis| millis as i64 / 1_000)
            .unwrap_or_else(crate::now_seconds);
        Some(Tick {
            instrument: symbol,
            bid: book.0,
            ask: book.1,
            ts,
        })
    }
}

/// Bybit refuses a subscribe message with more than this many args (26.4).
pub const ARGS_PER_SUBSCRIBE: usize = 10;

/// A subscribe ack that says no: the reason, for the warning. Ticks, pongs and
/// successful acks are `None`.
pub fn ack_error(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("op")?.as_str()? != "subscribe" {
        return None;
    }
    if value.get("success")?.as_bool()? {
        return None;
    }
    Some(
        value
            .get("ret_msg")
            .and_then(Value::as_str)
            .unwrap_or("no reason")
            .to_owned(),
    )
}

/// A merged tick as the supervisor's line.
fn tick_line(tick: &Tick) -> String {
    serde_json::json!({"s": tick.instrument, "b": tick.bid, "a": tick.ask, "ts": tick.ts})
        .to_string()
}

/// Parse the merged line this module emits.
pub fn parse_tick(line: &str) -> Option<Tick> {
    let value: Value = serde_json::from_str(line).ok()?;
    Some(Tick {
        instrument: value.get("s")?.as_str()?.to_owned(),
        bid: number(value.get("b")?)?,
        ask: number(value.get("a")?)?,
        ts: value
            .get("ts")
            .and_then(Value::as_i64)
            .unwrap_or_else(crate::now_seconds),
    })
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
        self.market.label()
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

    const SPOT_INFO: &str = include_str!("../../../fixtures/bybit-spot-instruments-info.json");
    const SPOT_KLINE: &str = include_str!("../../../fixtures/bybit-spot-kline.json");
    const LINEAR_INFO: &str = include_str!("../../../fixtures/bybit-linear-instruments-info.json");
    const LINEAR_KLINE: &str = include_str!("../../../fixtures/bybit-linear-kline.json");
    const PAGE1: &str = include_str!("../../../fixtures/bybit-linear-page1.json");
    const PAGE2: &str = include_str!("../../../fixtures/bybit-linear-page2.json");
    const CLOSED: &str = include_str!("../../../fixtures/bybit-linear-closed-ftt.json");

    #[test]
    fn spot_instruments_and_symbols_carry_no_suffix() {
        let instruments = parse_instruments(SPOT_INFO, BybitMarket::Spot).expect("parse");
        assert_eq!(instruments.len(), 1);
        assert_eq!(instruments[0].name, "BTCUSDT");
        assert_eq!(instruments[0].display_name, "BTC/USDT");
        assert_eq!(instruments[0].display_precision, 1);

        let symbols = symbols(&instruments, BybitMarket::Spot);
        assert_eq!(symbols[0].name, "bybit:BTCUSDT");
        assert_eq!(symbols[0].category, "CRYPTO");
    }

    #[test]
    fn linear_instruments_get_the_perpetual_suffix() {
        let instruments = parse_instruments(LINEAR_INFO, BybitMarket::Linear).expect("parse");
        let symbols = symbols(&instruments, BybitMarket::Linear);
        assert_eq!(symbols[0].name, "bybit:BTCUSDT.P");
        assert_eq!(symbols[0].display_name.as_deref(), Some("BTC/USDT"));
    }

    #[test]
    fn linear_keeps_only_trading_usdt_perpetuals() {
        // The captured page holds a dated `LinearFutures` and a USDC perp:
        // neither belongs in the Crypto list.
        let (instruments, cursor) = parse_page(PAGE1, BybitMarket::Linear).expect("parse");
        let names: Vec<&str> = instruments
            .iter()
            .map(|instrument| instrument.name.as_str())
            .collect();
        assert_eq!(names, ["0GUSDT", "1000000BABYDOGEUSDT"]);
        assert!(!cursor.is_empty(), "the first page points at the next one");
    }

    #[test]
    fn a_closed_listing_is_not_an_instrument() {
        // Captured `instruments-info?symbol=FTTUSDT`: `Closed`, still listed.
        assert!(parse_instruments(CLOSED, BybitMarket::Linear)
            .expect("parse")
            .is_empty());
    }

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

    #[test]
    fn klines_arrive_newest_first_and_leave_oldest_first() {
        for reply in [SPOT_KLINE, LINEAR_KLINE] {
            let candles = parse_klines(reply).expect("parse");
            assert_eq!(candles.len(), 3);
            assert!(
                candles[0].time < candles[1].time && candles[1].time < candles[2].time,
                "oldest first"
            );
            assert_eq!(candles[2].time, 1_796_564_700);
        }
    }

    #[test]
    fn intervals_map_to_bybit_values() {
        assert_eq!(interval("15m"), Some("15"));
        assert_eq!(interval("H1"), Some("60"));
        assert_eq!(interval("1M"), Some("M"));
        // Bybit has 3m/6h/12h but no 3h or 8h.
        assert_eq!(interval("3m"), Some("3"));
        assert_eq!(interval("6h"), Some("360"));
        assert_eq!(interval("12h"), Some("720"));
        assert_eq!(interval("3h"), None);
        assert_eq!(interval("8h"), None);
        for id in TIMEFRAMES {
            assert!(interval(id).is_some(), "{id}");
        }
    }

    const LINEAR_TICKERS: &str = include_str!("../../../fixtures/bybit-linear-tickers.json");
    const SPOT_ORDERBOOK: &str = include_str!("../../../fixtures/bybit-spot-orderbook1.json");

    #[test]
    fn linear_snapshots_and_deltas_merge_into_ticks() {
        let file = LINEAR_TICKERS;
        assert!(file.contains("\"type\":\"snapshot\""));
        assert!(file.contains("\"type\":\"delta\""));
        let mut merger = TickerMerger::default();
        let mut ticks = Vec::new();
        let mut deltas_before_book = 0;
        for line in file.lines() {
            if line.contains("\"type\":\"delta\"") && merger.books.is_empty() {
                deltas_before_book += 1;
            }
            if let Some(tick) = merger.feed(line) {
                assert!(tick.bid > 0.0 && tick.ask > tick.bid, "{tick:?}");
                ticks.push(tick);
            }
        }
        assert!(ticks.iter().any(|tick| tick.instrument == "BTCUSDT"));
        assert!(ticks.iter().any(|tick| tick.instrument == "ETHUSDT"));
        // Every delta completes a book: nothing is emitted half-built.
        assert!(merger
            .books
            .values()
            .all(|(bid, ask)| *bid > 0.0 && *ask > 0.0));
        assert!(deltas_before_book == 0, "fixture starts with snapshots");
    }

    #[test]
    fn spot_level_one_book_snapshots_become_ticks() {
        let mut merger = TickerMerger::default();
        let mut ticks = 0;
        for line in SPOT_ORDERBOOK.lines() {
            if let Some(tick) = merger.feed(line) {
                assert!(tick.bid > 0.0 && tick.ask > tick.bid, "{tick:?}");
                ticks += 1;
            }
        }
        assert!(ticks > 0);
        // An ack/pong line is not a tick.
        assert_eq!(merger.feed(r#"{"success":true,"ret_msg":"pong"}"#), None);
    }

    #[test]
    fn a_reconnect_starts_from_an_empty_merger() {
        // A fresh `TickerMerger` per connection is what keeps the first delta
        // after a reconnect from pairing with a price from the old socket.
        let snapshot = r#"{"type":"snapshot","data":{"symbol":"BTCUSDT","bid1Price":"1.5","ask1Price":"1.6"}}"#;
        let lone_ask = r#"{"type":"delta","data":{"symbol":"BTCUSDT","ask1Price":"2.0"}}"#;

        let mut before = TickerMerger::default();
        assert!(before.feed(snapshot).is_some());
        // The stale merger would emit a tick built from the old bid.
        assert!(before.feed(lone_ask).is_some());

        let mut after = TickerMerger::default();
        assert_eq!(after.feed(lone_ask), None, "no bid yet on this socket");
    }

    #[test]
    fn the_stream_pings_every_twenty_seconds() {
        let stream = BybitStream::spot();
        assert_eq!(stream.ping_every, Duration::from_secs(20));
        assert_eq!(PING_EVERY, Duration::from_secs(20));
    }

    #[test]
    fn merged_lines_round_trip_through_parse_tick() {
        let tick = Tick {
            instrument: "BTCUSDT".to_owned(),
            bid: 1.5,
            ask: 1.6,
            ts: 42,
        };
        assert_eq!(parse_tick(&tick_line(&tick)), Some(tick));
    }

    #[test]
    fn a_non_zero_ret_code_is_an_error() {
        let body = r#"{"retCode":10001,"retMsg":"params error","result":{}}"#;
        assert!(parse_instruments(body, BybitMarket::Spot).is_err());
        assert!(parse_klines(body).is_err());
    }
}

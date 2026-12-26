//! Bybit instrument, kline and ticker parsing plus mapping (docs/ROADMAP.md -> 25.6, 67.5).

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use crate::oanda::{Candle, Instrument, Symbol};
use crate::pricing::Tick;
use crate::source::SourceId;
use crate::venue::{crypto_instrument, crypto_symbols, decimals, kline, number};

pub const BASE: &str = "https://api.bybit.com";
pub const SPOT_STREAM: &str = "wss://stream.bybit.com/v5/public/spot";
pub const LINEAR_STREAM: &str = "wss://stream.bybit.com/v5/public/linear";

/// The largest page `instruments-info` serves; the default is 500 (26.6).
pub const INSTRUMENTS_PAGE: usize = 1_000;

/// Bybit calls perpetuals "linear"; the terminal calls them perps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BybitMarket {
    Spot,
    Linear,
}

impl BybitMarket {
    pub fn category(self) -> &'static str {
        match self {
            Self::Spot => "spot",
            Self::Linear => "linear",
        }
    }

    pub fn source_id(self) -> SourceId {
        match self {
            Self::Spot => SourceId::BybitSpot,
            Self::Linear => SourceId::BybitLinear,
        }
    }

    /// Spot tickers carry no bid/ask, so spot subscribes to level 1 of the
    /// book; linear tickers do carry `bid1Price`/`ask1Price`.
    pub fn topic(self, symbol: &str) -> String {
        match self {
            Self::Spot => format!("orderbook.1.{symbol}"),
            Self::Linear => format!("tickers.{symbol}"),
        }
    }

    pub fn stream_url(self) -> &'static str {
        match self {
            Self::Spot => SPOT_STREAM,
            Self::Linear => LINEAR_STREAM,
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
pub fn parse_page(body: &str, market: BybitMarket) -> Result<(Vec<Instrument>, String), String> {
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
        .map(|instrument| {
            let precision = decimals(&instrument.price_filter.tick_size);
            crypto_instrument(
                instrument.symbol,
                instrument.base_coin,
                instrument.quote_coin,
                precision,
            )
        })
        .collect();
    Ok((parsed, instruments.next_page_cursor))
}

pub fn parse_instruments(body: &str, market: BybitMarket) -> Result<Vec<Instrument>, String> {
    parse_page(body, market).map(|(instruments, _)| instruments)
}

/// The terminal `Symbol` for a Bybit instrument.
pub fn symbols(instruments: &[Instrument], market: BybitMarket) -> Vec<Symbol> {
    crypto_symbols(instruments, market.source_id())
}

#[derive(Debug, Deserialize)]
struct Klines {
    /// Newest first, `[start, open, high, low, close, volume, turnover]`.
    list: Vec<Vec<Value>>,
}

pub fn parse_klines(body: &str) -> Result<Vec<Candle>, String> {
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
            kline(row, time)
        })
        .collect::<Result<Vec<_>, String>>()?;
    candles.reverse(); // the API is newest first, the adapter contract oldest first
    Ok(candles)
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
    pub fn feed_at(&mut self, line: &str, now_secs: i64) -> Option<Tick> {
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
            .unwrap_or(now_secs);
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
pub fn tick_line(tick: &Tick) -> String {
    serde_json::json!({"s": tick.instrument, "b": tick.bid, "a": tick.ask, "ts": tick.ts})
        .to_string()
}

/// Parse the merged line this module emits.
pub fn parse_tick_at(line: &str, now_secs: i64) -> Option<Tick> {
    let value: Value = serde_json::from_str(line).ok()?;
    Some(Tick {
        instrument: value.get("s")?.as_str()?.to_owned(),
        bid: number(value.get("b")?)?,
        ask: number(value.get("a")?)?,
        ts: value.get("ts").and_then(Value::as_i64).unwrap_or(now_secs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT_INFO: &str = include_str!("../../../fixtures/bybit-spot-instruments-info.json");
    const SPOT_KLINE: &str = include_str!("../../../fixtures/bybit-spot-kline.json");
    const LINEAR_INFO: &str = include_str!("../../../fixtures/bybit-linear-instruments-info.json");
    const LINEAR_KLINE: &str = include_str!("../../../fixtures/bybit-linear-kline.json");
    const PAGE1: &str = include_str!("../../../fixtures/bybit-linear-page1.json");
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
            if let Some(tick) = merger.feed_at(line, 0) {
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
            if let Some(tick) = merger.feed_at(line, 0) {
                assert!(tick.bid > 0.0 && tick.ask > tick.bid, "{tick:?}");
                ticks += 1;
            }
        }
        assert!(ticks > 0);
        // An ack/pong line is not a tick.
        assert_eq!(
            merger.feed_at(r#"{"success":true,"ret_msg":"pong"}"#, 0),
            None
        );
    }

    #[test]
    fn a_reconnect_starts_from_an_empty_merger() {
        // A fresh `TickerMerger` per connection is what keeps the first delta
        // after a reconnect from pairing with a price from the old socket.
        let snapshot = r#"{"type":"snapshot","data":{"symbol":"BTCUSDT","bid1Price":"1.5","ask1Price":"1.6"}}"#;
        let lone_ask = r#"{"type":"delta","data":{"symbol":"BTCUSDT","ask1Price":"2.0"}}"#;

        let mut before = TickerMerger::default();
        assert!(before.feed_at(snapshot, 0).is_some());
        // The stale merger would emit a tick built from the old bid.
        assert!(before.feed_at(lone_ask, 0).is_some());

        let mut after = TickerMerger::default();
        assert_eq!(
            after.feed_at(lone_ask, 0),
            None,
            "no bid yet on this socket"
        );
    }

    #[test]
    fn merged_lines_round_trip_through_parse_tick() {
        let tick = Tick {
            instrument: "BTCUSDT".to_owned(),
            bid: 1.5,
            ask: 1.6,
            ts: 42,
        };
        assert_eq!(parse_tick_at(&tick_line(&tick), 0), Some(tick));
    }

    #[test]
    fn a_non_zero_ret_code_is_an_error() {
        let body = r#"{"retCode":10001,"retMsg":"params error","result":{}}"#;
        assert!(parse_instruments(body, BybitMarket::Spot).is_err());
        assert!(parse_klines(body).is_err());
    }
}

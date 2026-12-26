//! Binance instrument and kline parsing plus shared tick helpers (docs/ROADMAP.md -> 25.3, 67.5).

use serde::Deserialize;
use serde_json::Value;

use crate::oanda::{Candle, Instrument, Symbol};
use crate::pricing::Tick;
use crate::source::SourceId;
use crate::venue::{crypto_instrument, crypto_symbols, decimals, kline};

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
    pub fn stream_base(self) -> &'static str {
        match self {
            Self::Spot => SPOT_STREAM,
            Self::Perp => PERP_STREAM,
        }
    }

    pub fn exchange_info_path(self) -> &'static str {
        match self {
            Self::Spot => "/api/v3/exchangeInfo",
            Self::Perp => "/fapi/v1/exchangeInfo",
        }
    }

    pub fn klines_path(self) -> &'static str {
        match self {
            Self::Spot => "/api/v3/klines",
            Self::Perp => "/fapi/v1/klines",
        }
    }

    pub fn source_id(self) -> SourceId {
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

pub fn parse_instruments(body: &str, market: BinanceMarket) -> Result<Vec<Instrument>, String> {
    let info: ExchangeInfo =
        serde_json::from_str(body).map_err(|error| format!("binance exchangeInfo: {error}"))?;
    Ok(info
        .symbols
        .into_iter()
        .filter(|symbol| tradable(symbol, market))
        .map(|symbol| {
            let precision = symbol
                .filters
                .iter()
                .find(|filter| filter.filter_type == "PRICE_FILTER")
                .map(|filter| decimals(&filter.tick_size))
                .unwrap_or(8);
            crypto_instrument(
                symbol.symbol,
                symbol.base_asset,
                symbol.quote_asset,
                precision,
            )
        })
        .collect())
}

/// The terminal `Symbol` for a Binance instrument.
pub fn symbols(instruments: &[Instrument], market: BinanceMarket) -> Vec<Symbol> {
    crypto_symbols(instruments, market.source_id())
}

/// `[openTime, open, high, low, close, volume, …]`, oldest first.
pub fn parse_klines(body: &str) -> Result<Vec<Candle>, String> {
    let rows: Vec<Vec<Value>> =
        serde_json::from_str(body).map_err(|error| format!("binance klines: {error}"))?;
    rows.iter()
        .map(|row| {
            let time = row
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "kline time".to_owned())?;
            kline(row, time)
        })
        .collect()
}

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
pub fn parse_tick_at(line: &str, now_secs: i64) -> Option<Tick> {
    let value: Value = serde_json::from_str(line).ok()?;
    let data = value.get("data").unwrap_or(&value);
    let instrument = data.get("s")?.as_str()?.to_owned();
    let bid = data.get("b")?.as_str()?.parse().ok()?;
    let ask = data.get("a")?.as_str()?.parse().ok()?;
    Some(Tick {
        instrument,
        bid,
        ask,
        ts: now_secs,
    })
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

    #[test]
    fn the_combined_url_lists_every_symbol() {
        let url = stream_url(SPOT_STREAM, &["BTCUSDT".to_owned(), "ethusdt".to_owned()]);
        assert_eq!(
            url,
            "wss://stream.binance.com:9443/stream?streams=btcusdt@bookTicker/ethusdt@bookTicker"
        );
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

        let ticks: Vec<Tick> = PERP_TICKERS
            .lines()
            .filter_map(|line| parse_tick_at(line, 0))
            .collect();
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

//! Shared plumbing for the crypto venues (docs/ROADMAP.md → 70.31).

use serde_json::Value;

use crate::{
    net::Route,
    oanda::{Candle, Instrument, Symbol},
    pricing::BoxFuture,
    source::SourceId,
};

pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

/// Decimal places in a fixed-point string (`0.01000000` → 2).
pub fn decimals(tick_size: &str) -> u32 {
    let trimmed = tick_size.trim_end_matches('0');
    trimmed
        .split_once('.')
        .map(|(_, fraction)| fraction.len() as u32)
        .unwrap_or(0)
}

/// Boxed fallible venue call returned by the REST and stream traits.
pub type VenueFuture<T> = BoxFuture<Result<T, String>>;

/// One venue listing → the terminal's CRYPTO instrument shape.
pub(crate) fn crypto_instrument(
    name: String,
    base: String,
    quote: String,
    display_precision: u32,
) -> Instrument {
    let display_name = format!("{base}/{quote}");
    Instrument {
        market_hours: None,
        name,
        kind: "CRYPTO".to_owned(),
        display_name,
        display_precision,
        quote_currency: quote,
        margin_rate: 1.0,
    }
}

/// Instrument list → sorted terminal symbols decorated with source/market.
pub(crate) fn crypto_symbols(instruments: &[Instrument], source: SourceId) -> Vec<Symbol> {
    let venue = source.venue();
    let suffix = if source.market() == "perp" { ".P" } else { "" };
    let mut symbols: Vec<Symbol> = instruments
        .iter()
        .map(|instrument| {
            let tick = 10f64.powi(-(instrument.display_precision as i32));
            let name = format!("{venue}:{}{suffix}", instrument.name);
            Symbol {
                id: name.clone(),
                name,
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
                source: venue.to_owned(),
                market: source.market().to_owned(),
                rollover_anchor: oc_core::stepper::Anchor::UtcDay,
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

/// One positional kline row with its timestamp already extracted.
pub(crate) fn kline(row: &[Value], time: i64) -> Result<Candle, String> {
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
}

/// Display name for a crypto source in reconnect warnings.
pub(crate) fn label(source: SourceId) -> &'static str {
    match source {
        SourceId::BinanceSpot => "Binance spot",
        SourceId::BinancePerp => "Binance perp",
        SourceId::BybitSpot => "Bybit spot",
        SourceId::BybitLinear => "Bybit linear",
        _ => source.venue(),
    }
}

/// One venue's REST client/source: base URL, proxy route and shared GET.
#[derive(Clone)]
pub struct RestClient<M> {
    http: reqwest::Client,
    base: String,
    pub(crate) route: Route,
    pub(crate) source: SourceId,
    pub(crate) market: M,
}

impl<M> RestClient<M> {
    pub(crate) fn new(market: M, source: SourceId, base: &str) -> Self {
        Self {
            http: Route::direct().http(crate::net::ClientKind::Rest),
            base: base.to_owned(),
            route: Route::direct(),
            source,
            market,
        }
    }

    /// Where this client leaves from (66.2).
    pub fn with_route(mut self, route: Route) -> Self {
        self.http = route.http(crate::net::ClientKind::Rest);
        self.route = route;
        self
    }

    /// Tests point this at a mock instead of the real host.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    pub(crate) async fn get(&self, path: &str) -> Result<String, String> {
        let label = self.source.venue();
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .map_err(|error| format!("{label}: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("{label} {status}: {body}"));
        }
        response
            .text()
            .await
            .map_err(|error| format!("{label}: {error}"))
    }
}

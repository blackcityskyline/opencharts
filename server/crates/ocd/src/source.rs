//! Market sources: one trait for REST instruments/candles and the price
//! stream, plus the `venue:SYMBOL[.P]` grammar shared by every endpoint.
//!
//! OANDA keeps its bare ids (`EURUSD`), so stored drawings and KV keys keep
//! working. Crypto ids name the venue and the market: `binance:BTCUSDT` is
//! spot, `binance:BTCUSDT.P` is a perpetual (docs/ROADMAP.md → 25.2).

use crate::{
    oanda::{Candle, CandleRequest, Instrument, OandaClient, Symbol},
    pricing::{BoxFuture, LineFeed, OandaPricing, PriceSource},
};

pub use oc_core::source::{SourceId, VenueSymbol};

/// REST instruments/candles and the live price stream of one venue.
pub trait MarketSource: Send + Sync + 'static {
    fn id(&self) -> SourceId;
    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>>;
    /// `Instrument` → terminal `Symbol`, decorated with `source` and `market`.
    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol>;
    /// Whether the venue can serve this chart timeframe. The global list is
    /// wider: Binance has no `2h`, Bybit has no `3h`.
    fn accepts(&self, timeframe: &str) -> bool {
        crate::oanda::granularity(timeframe).is_some()
    }
    /// Chart ids this venue serves, for the unknown-timeframe error (26.8).
    fn timeframes(&self) -> Vec<&'static str> {
        crate::oanda::timeframe_ids()
    }
    fn candles(&self, request: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>>;
    fn stream(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>>;
}

/// OANDA behind the trait, exactly the behaviour the router had before.
pub struct OandaSource {
    client: OandaClient,
    pricing: OandaPricing,
}

impl OandaSource {
    pub fn new(client: OandaClient) -> Self {
        let pricing = OandaPricing::from_client(&client);
        Self { client, pricing }
    }

    pub fn client(&self) -> &OandaClient {
        &self.client
    }
}

/// The same object is the stream source: OANDA's pricing feed rides the
/// credentials the REST client already holds.
impl PriceSource for OandaSource {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }

    fn name(&self) -> &'static str {
        "OANDA"
    }

    fn parse(&self, line: &str) -> Option<crate::pricing::Tick> {
        crate::pricing::parse_line(line)
    }

    fn connect(
        &self,
        instruments: Vec<String>,
    ) -> crate::pricing::BoxFuture<Result<LineFeed, String>> {
        self.pricing.connect(instruments)
    }
}

impl MarketSource for OandaSource {
    fn id(&self) -> SourceId {
        SourceId::Oanda
    }

    fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
        crate::oanda::symbols(instruments)
    }

    fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            client
                .instruments()
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn candles(&self, request: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            client
                .candles(&request)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn stream(&self, symbols: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
        self.pricing.connect(symbols)
    }
}

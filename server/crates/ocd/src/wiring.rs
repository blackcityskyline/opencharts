//! Startup wiring: the sources the process runs (docs/ROADMAP.md → 26.1).
//!
//! One place decides which venues exist, so "registered for REST" and "spawned
//! for the stream" can never drift apart again — that drift left the OANDA
//! supervisor unspawned after 25.8 and FX ticks and FX alerts dead on the box.

use std::sync::Arc;

use crate::{
    config::Config,
    oanda::OandaClient,
    pricing::PriceSource,
    source::{MarketSource, SourceId},
};

/// One venue, seen through both seams: REST (`/api/symbols`, `/api/candles`)
/// and the live stream (one supervisor per source).
pub struct Wired {
    pub market: Arc<dyn MarketSource>,
    pub stream: Arc<dyn PriceSource>,
}

impl Wired {
    pub fn id(&self) -> SourceId {
        self.stream.id()
    }
}

/// The REST client for the configured OANDA credentials, if any. Kept apart
/// from [`build_sources`] because the candles task needs the client itself.
pub fn oanda_client(config: &Config) -> Option<OandaClient> {
    config.oanda.as_ref().map(|credentials| {
        OandaClient::new(
            credentials.token(),
            credentials.account(),
            credentials.env(),
        )
    })
}

/// One concrete source as both seams.
fn wire<T: MarketSource + PriceSource>(source: Arc<T>) -> Wired {
    Wired {
        market: source.clone(),
        stream: source,
    }
}

/// OANDA first (only with a token), then the four crypto markets. A venue that
/// answers nothing leaves the others alone; the supervisor and the list fetch
/// both report it.
pub fn build_sources(config: &Config) -> Vec<Wired> {
    let mut wired = Vec::new();
    if let Some(client) = oanda_client(config) {
        let source = Arc::new(crate::source::OandaSource::new(client));
        wired.push(Wired {
            market: source.clone(),
            stream: source,
        });
    }
    wired.push(wire(Arc::new(crate::binance::BinanceSource::spot())));
    wired.push(wire(Arc::new(crate::binance::BinanceSource::perp())));
    wired.push(wire(Arc::new(crate::bybit::BybitSource::spot())));
    wired.push(wire(Arc::new(crate::bybit::BybitSource::linear())));
    wired
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(oanda: Option<crate::oanda::Credentials>) -> Config {
        Config {
            bind: "0.0.0.0:8787".to_owned(),
            db: "/data/ocd.sqlite".into(),
            password: "secret".to_owned(),
            symbols: Vec::new(),
            crypto_symbols: Vec::new(),
            sessions: oc_core::sessions::Sessions::defaults(),
            master_key: None,
            trading_idle_secs: 900,
            calendar: true,
            oanda,
        }
    }

    fn ids(config: &Config) -> Vec<&'static str> {
        build_sources(config)
            .iter()
            .map(|wired| wired.id().venue())
            .collect()
    }

    #[test]
    fn oanda_is_the_first_stream_when_it_is_configured() {
        let credentials =
            crate::oanda::Credentials::new("token", "account", crate::oanda::OandaEnv::Practice);
        let wired = build_sources(&config(Some(credentials)));
        assert_eq!(wired.len(), 5);
        assert_eq!(wired[0].id(), SourceId::Oanda);
        assert_eq!(
            ids(&config(Some(crate::oanda::Credentials::new(
                "t",
                "a",
                crate::oanda::OandaEnv::Practice
            )))),
            ["oanda", "binance", "binance", "bybit", "bybit"]
        );
    }

    #[test]
    fn without_a_token_the_crypto_venues_are_still_there() {
        let wired = build_sources(&config(None));
        assert_eq!(wired.len(), 4);
        assert!(wired.iter().all(|wired| wired.id() != SourceId::Oanda));
    }
}

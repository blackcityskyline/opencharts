//! Market source grammar shared by REST, streams and routes (67.5).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceId {
    Oanda,
    BinanceSpot,
    BinancePerp,
    BybitSpot,
    BybitLinear,
    /// One cTrader account (`ctrader:EURUSD`, docs/CTRADER.md).
    Ctrader,
}

impl SourceId {
    pub fn venue(self) -> &'static str {
        match self {
            Self::Oanda => "oanda",
            Self::BinanceSpot | Self::BinancePerp => "binance",
            Self::BybitSpot | Self::BybitLinear => "bybit",
            Self::Ctrader => "ctrader",
        }
    }

    pub fn market(self) -> &'static str {
        match self {
            Self::Oanda | Self::Ctrader => "fx",
            Self::BinanceSpot | Self::BybitSpot => "spot",
            Self::BinancePerp | Self::BybitLinear => "perp",
        }
    }

    fn from_venue(venue: &str, perpetual: bool) -> Option<Self> {
        match (venue.to_ascii_lowercase().as_str(), perpetual) {
            ("oanda", false) => Some(Self::Oanda),
            ("binance", false) => Some(Self::BinanceSpot),
            ("binance", true) => Some(Self::BinancePerp),
            ("bybit", false) => Some(Self::BybitSpot),
            ("bybit", true) => Some(Self::BybitLinear),
            ("ctrader", false) => Some(Self::Ctrader),
            _ => None,
        }
    }
}

/// A terminal symbol: which source serves it and the venue's own spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VenueSymbol {
    pub source: SourceId,
    pub symbol: String,
}

impl VenueSymbol {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let (source, body) = match raw.split_once(':') {
            Some((venue, body)) => {
                let perpetual = body.to_ascii_uppercase().ends_with(".P");
                let body = if perpetual {
                    &body[..body.len() - 2]
                } else {
                    body
                };
                let source = SourceId::from_venue(venue, perpetual)
                    .ok_or_else(|| format!("unknown venue {venue}"))?;
                (source, body)
            }
            None => (SourceId::Oanda, raw),
        };
        let symbol = body.trim().to_ascii_uppercase();
        let valid = !symbol.is_empty()
            && symbol
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err(format!("bad symbol {body:?}"));
        }
        Ok(Self { source, symbol })
    }

    /// 57.8: the terminal's own id for this symbol, whatever spelling the
    /// configuration used. OANDA lists `NAS100_USD` and the terminal calls it
    /// `NAS100USD`; every other venue's id is its own name. Applied where a
    /// name enters — a configured list, a route, a job — so nothing downstream
    /// compares two spellings. Idempotent: an id that is already terminal is
    /// unchanged.
    pub fn canonical(&self) -> Self {
        let symbol = match self.source {
            SourceId::Oanda => crate::oanda::from_instrument(&self.symbol),
            _ => self.symbol.clone(),
        };
        Self {
            source: self.source,
            symbol,
        }
    }

    pub fn format(&self) -> String {
        match self.source {
            SourceId::Oanda => self.symbol.clone(),
            other => {
                let suffix = if other.market() == "perp" { ".P" } else { "" };
                format!("{}:{}{}", other.venue(), self.symbol, suffix)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_round_trip_through_the_venue_grammar() {
        let cases = [
            ("EURUSD", SourceId::Oanda, "EURUSD"),
            ("binance:BTCUSDT", SourceId::BinanceSpot, "binance:BTCUSDT"),
            (
                "binance:btcusdt.p",
                SourceId::BinancePerp,
                "binance:BTCUSDT.P",
            ),
            ("bybit:ETHUSDT", SourceId::BybitSpot, "bybit:ETHUSDT"),
            ("bybit:ETHUSDT.P", SourceId::BybitLinear, "bybit:ETHUSDT.P"),
            ("BTCUSDT", SourceId::Oanda, "BTCUSDT"),
        ];
        for (raw, source, formatted) in cases {
            let parsed = VenueSymbol::parse(raw).expect(raw);
            assert_eq!(parsed.source, source, "{raw}");
            assert_eq!(parsed.format(), formatted, "{raw}");
            assert_eq!(VenueSymbol::parse(&parsed.format()).unwrap(), parsed);
        }
    }

    /// 57.8: the configuration and the archive meet at one rule. OANDA lists
    /// `NAS100_USD` and the terminal calls it `NAS100USD`.
    #[test]
    fn a_configured_name_resolves_to_the_terminal_id() {
        let id = |text: &str| VenueSymbol::parse(text).expect(text).canonical().format();
        assert_eq!(id("EUR_USD"), "EURUSD");
        assert_eq!(id("NAS100_USD"), "NAS100USD");
        // A name that arrived already resolved is unchanged, so every route may
        // resolve its input whatever spelling the caller used.
        assert_eq!(id("EURUSD"), "EURUSD");
        assert_eq!(id("NAS100USD"), "NAS100USD");
        assert_eq!(id("binance:BTCUSDT"), "binance:BTCUSDT");
        assert_eq!(id("binance:BTCUSDT.P"), "binance:BTCUSDT.P");
    }

    #[test]
    fn unknown_venues_and_bad_symbols_are_rejected() {
        assert!(VenueSymbol::parse("kraken:BTCUSDT").is_err());
        assert!(VenueSymbol::parse("binance:BTC.USDT").is_err());
        assert!(VenueSymbol::parse("   ").is_err());
    }
}

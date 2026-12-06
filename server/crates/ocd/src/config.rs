//! Process configuration, read once at startup (BACKEND.md → Configuration).

use std::{fmt, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub bind: String,
    pub db: PathBuf,
    pub password: String,
    /// `OCD_SYMBOLS`, OANDA form; empty means "only what tabs ask for".
    pub symbols: Vec<String>,
    /// `OCD_CRYPTO_SYMBOLS`, terminal ids (`binance:BTCUSDT.P`). The default
    /// lists only contracts that were `TRADING` on the live `exchangeInfo` /
    /// `instruments-info` on 2026-12-06; a halted one is dropped by the
    /// resolver anyway because it never enters the fetched list.
    pub crypto_symbols: Vec<String>,
}

/// `binance:BTCUSDT`, `bybit:BTCUSDT.P` — the always-on crypto set.
pub const DEFAULT_CRYPTO_SYMBOLS: &str =
    "binance:BTCUSDT,binance:BTCUSDT.P,bybit:BTCUSDT,bybit:BTCUSDT.P";

/// Comma-separated, trimmed, empty entries dropped.
fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .map(str::to_owned)
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(&'static str);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Test seam: the `lookup` closure stands in for the environment.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let password = lookup("OCD_PASSWORD")
            .filter(|value| !value.is_empty())
            .ok_or(ConfigError("OCD_PASSWORD is required"))?;
        Ok(Self {
            bind: lookup("OCD_BIND").unwrap_or_else(|| "0.0.0.0:8787".to_owned()),
            db: lookup("OCD_DB")
                .unwrap_or_else(|| "/data/ocd.sqlite".to_owned())
                .into(),
            password,
            symbols: list(lookup("OCD_SYMBOLS").as_deref().unwrap_or_default()),
            crypto_symbols: list(
                lookup("OCD_CRYPTO_SYMBOLS")
                    .as_deref()
                    .unwrap_or(DEFAULT_CRYPTO_SYMBOLS),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_to_start_without_a_password() {
        assert!(Config::from_lookup(|_| None).is_err());
        assert!(Config::from_lookup(|_| Some(String::new())).is_err());
    }

    #[test]
    fn defaults_bind_and_database() {
        let config =
            Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
                .unwrap();
        assert_eq!(config.bind, "0.0.0.0:8787");
        assert_eq!(config.db, PathBuf::from("/data/ocd.sqlite"));
        assert!(config.symbols.is_empty());
        assert_eq!(
            config.crypto_symbols,
            [
                "binance:BTCUSDT",
                "binance:BTCUSDT.P",
                "bybit:BTCUSDT",
                "bybit:BTCUSDT.P"
            ]
        );
    }

    #[test]
    fn crypto_symbols_are_configurable_and_trimmed() {
        let config = Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OCD_CRYPTO_SYMBOLS" => Some(" binance:ETHUSDT , ,bybit:ETHUSDT.P ".to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            config.crypto_symbols,
            ["binance:ETHUSDT", "bybit:ETHUSDT.P"]
        );
    }
}

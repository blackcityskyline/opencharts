//! Process configuration, read once at startup (BACKEND.md → Configuration).

use std::{fmt, path::PathBuf};

use oc_core::sessions::{Sessions, DEFAULT_SESSIONS};

use crate::oanda::{Credentials, OandaEnv};

#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    pub bind: String,
    pub db: PathBuf,
    pub password: String,
    /// `OCD_SYMBOLS`, OANDA form; empty means "only what tabs ask for".
    pub symbols: Vec<String>,
    /// `OANDA_TOKEN` + `OANDA_ACCOUNT_ID`; `None` means no FX at all.
    pub oanda: Option<Credentials>,
    /// `OCD_CRYPTO_SYMBOLS`, terminal ids (`binance:BTCUSDT.P`). The default
    /// lists only contracts that were `TRADING` on the live `exchangeInfo` /
    /// `instruments-info` on 2026-12-06; a halted one is dropped by the
    /// resolver anyway because it never enters the fetched list.
    pub crypto_symbols: Vec<String>,
    /// `OCD_SESSIONS`, the same JSON the kv key `oc_sessions` holds. The kv
    /// key wins over this at read time (38.1).
    pub sessions: Sessions,
    /// `OCD_MASTER_KEY_FILE`: 32 random bytes, mode 0600, outside the database
    /// and outside git (39.1). `None` turns the secret store off.
    pub master_key: Option<PathBuf>,
    /// `OCD_TRADING_IDLE_SECS`, default 900 (39.3).
    pub trading_idle_secs: i64,
    /// `OCD_CONVERSION_TTL_SECS`, default 120 (70.23).
    pub conversion_ttl_secs: i64,
    /// `OCD_CALENDAR=off` turns the economic calendar job off; on by default.
    pub calendar: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("db", &self.db)
            .field("password", &"<redacted>")
            .field("symbols", &self.symbols)
            .field("oanda", &self.oanda)
            .field("crypto_symbols", &self.crypto_symbols)
            .field("sessions", &self.sessions)
            .field("master_key", &self.master_key)
            .field("trading_idle_secs", &self.trading_idle_secs)
            .field("conversion_ttl_secs", &self.conversion_ttl_secs)
            .field("calendar", &self.calendar)
            .finish()
    }
}

fn positive_seconds(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &str,
    default: i64,
    message: &'static str,
) -> Result<i64, ConfigError> {
    match lookup(key).filter(|value| !value.is_empty()) {
        None => Ok(default),
        Some(value) => value
            .parse::<i64>()
            .ok()
            .filter(|seconds| *seconds > 0)
            .ok_or(ConfigError(message)),
    }
}

/// BTC, ETH and SOL on all four venues: the always-on crypto set. TON is
/// listed nowhere in the captured instrument lists (Binance spot `BREAK`,
/// perp `SETTLING`, Bybit spot absent, linear `Closed`), so it is not here.
pub const DEFAULT_CRYPTO_SYMBOLS: &str = "binance:BTCUSDT,binance:BTCUSDT.P,\
binance:ETHUSDT,binance:ETHUSDT.P,binance:SOLUSDT,binance:SOLUSDT.P,\
bybit:BTCUSDT,bybit:BTCUSDT.P,bybit:ETHUSDT,bybit:ETHUSDT.P,\
bybit:SOLUSDT,bybit:SOLUSDT.P";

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
        // Half a credential pair is a configuration mistake, not "FX off": the
        // box would otherwise run without FX and say nothing (26.1).
        let token = lookup("OANDA_TOKEN").filter(|value| !value.is_empty());
        let account = lookup("OANDA_ACCOUNT_ID").filter(|value| !value.is_empty());
        let oanda = match (token, account) {
            (None, None) => None,
            (Some(token), Some(account)) => Some(Credentials::new(
                token,
                account,
                OandaEnv::from_env_value(lookup("OANDA_ENV").as_deref())
                    .map_err(|_| ConfigError("OANDA_ENV must be practice"))?,
            )),
            _ => return Err(ConfigError("OANDA_TOKEN and OANDA_ACCOUNT_ID go together")),
        };
        Ok(Self {
            bind: lookup("OCD_BIND").unwrap_or_else(|| "0.0.0.0:8787".to_owned()),
            db: lookup("OCD_DB")
                .unwrap_or_else(|| "/data/ocd.sqlite".to_owned())
                .into(),
            password,
            oanda,
            symbols: list(lookup("OCD_SYMBOLS").as_deref().unwrap_or_default()),
            crypto_symbols: list(
                lookup("OCD_CRYPTO_SYMBOLS")
                    .as_deref()
                    .unwrap_or(DEFAULT_CRYPTO_SYMBOLS),
            ),
            sessions: match lookup("OCD_SESSIONS").filter(|value| !value.is_empty()) {
                Some(json) => Sessions::parse(&json)
                    .map_err(|_| ConfigError("OCD_SESSIONS is not a session list"))?,
                None => Sessions::parse(DEFAULT_SESSIONS).expect("the built-in sessions are valid"),
            },
            master_key: lookup("OCD_MASTER_KEY_FILE")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            trading_idle_secs: positive_seconds(
                &lookup,
                "OCD_TRADING_IDLE_SECS",
                900,
                "OCD_TRADING_IDLE_SECS must be a positive integer",
            )?,
            conversion_ttl_secs: positive_seconds(
                &lookup,
                "OCD_CONVERSION_TTL_SECS",
                120,
                "OCD_CONVERSION_TTL_SECS must be a positive integer",
            )?,
            calendar: lookup("OCD_CALENDAR").as_deref() != Some("off"),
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
    fn the_master_key_path_is_read() {
        let config = Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OCD_MASTER_KEY_FILE" => Some("/data/master.key".to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(config.master_key, Some(PathBuf::from("/data/master.key")));
    }

    #[test]
    fn defaults_bind_and_database() {
        let config =
            Config::from_lookup(|key| (key == "OCD_PASSWORD").then(|| "secret".to_owned()))
                .unwrap();
        assert_eq!(config.bind, "0.0.0.0:8787");
        assert_eq!(config.db, PathBuf::from("/data/ocd.sqlite"));
        assert!(config.symbols.is_empty());
        assert_eq!(config.master_key, None);
        assert_eq!(config.trading_idle_secs, 900);
        assert_eq!(config.conversion_ttl_secs, 120);
        assert!(config.calendar);
        assert!(config.oanda.is_none());
        assert_eq!(
            config.crypto_symbols,
            [
                "binance:BTCUSDT",
                "binance:BTCUSDT.P",
                "binance:ETHUSDT",
                "binance:ETHUSDT.P",
                "binance:SOLUSDT",
                "binance:SOLUSDT.P",
                "bybit:BTCUSDT",
                "bybit:BTCUSDT.P",
                "bybit:ETHUSDT",
                "bybit:ETHUSDT.P",
                "bybit:SOLUSDT",
                "bybit:SOLUSDT.P"
            ]
        );
    }

    #[test]
    fn practice_credentials_are_read_and_a_live_env_is_refused() {
        let config = Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OANDA_TOKEN" => Some("token".to_owned()),
            "OANDA_ACCOUNT_ID" => Some("101-004-1-001".to_owned()),
            _ => None,
        })
        .unwrap();
        let credentials = config.oanda.as_ref().expect("credentials");
        assert_eq!(credentials.account(), "101-004-1-001");
        // The token never reaches a debug dump, which is what a startup log
        // prints when it dumps the config.
        let dump = format!("{config:?}");
        assert!(!dump.contains("token\""), "{dump}");
        assert!(!dump.contains("secret"), "the password leaked: {dump}");
        assert!(dump.contains("<redacted>"), "{dump}");

        assert!(Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OANDA_TOKEN" => Some("token".to_owned()),
            "OANDA_ACCOUNT_ID" => Some("101-004-1-001".to_owned()),
            "OANDA_ENV" => Some("live".to_owned()),
            _ => None,
        })
        .is_err());

        assert!(Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OANDA_TOKEN" => Some("token".to_owned()),
            _ => None,
        })
        .is_err());
    }

    #[test]
    fn the_conversion_limit_is_read_from_the_environment() {
        let config = Config::from_lookup(|key| match key {
            "OCD_PASSWORD" => Some("secret".to_owned()),
            "OCD_CONVERSION_TTL_SECS" => Some("300".to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(config.conversion_ttl_secs, 300);
    }

    #[test]
    fn malformed_numeric_settings_are_refused_not_defaulted() {
        for (key, value) in [
            ("OCD_TRADING_IDLE_SECS", "soon"),
            ("OCD_TRADING_IDLE_SECS", "0"),
            ("OCD_CONVERSION_TTL_SECS", "-5"),
            ("OCD_CONVERSION_TTL_SECS", "1.5"),
        ] {
            let result = Config::from_lookup(|name| match name {
                "OCD_PASSWORD" => Some("secret".to_owned()),
                other if other == key => Some(value.to_owned()),
                _ => None,
            });
            assert!(result.is_err(), "{key}={value} must not silently default");
        }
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

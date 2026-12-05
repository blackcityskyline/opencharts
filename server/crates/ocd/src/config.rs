//! Process configuration, read once at startup (BACKEND.md → Configuration).

use std::{fmt, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub bind: String,
    pub db: PathBuf,
    pub password: String,
    /// `OCD_SYMBOLS`, OANDA form; empty means "only what tabs ask for".
    pub symbols: Vec<String>,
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
            symbols: lookup("OCD_SYMBOLS")
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|symbol| !symbol.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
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
    }
}

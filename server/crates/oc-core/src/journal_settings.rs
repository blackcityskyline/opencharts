//! `oc_journal_settings` (docs/ROADMAP.md → 42.9).
//!
//! Validated in one place: the server reads the same key the UI writes, so a
//! malformed list must fall back to the defaults instead of stopping captures.

use serde::{Deserialize, Serialize};

pub const KEY: &str = "oc_journal_settings";
pub const DEFAULT_TFS: [&str; 3] = ["M5", "M15", "H1"];
pub const MAX_TFS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalSettings {
    /// Off by default: nothing is captured until the owner asks.
    pub auto_shots: bool,
    /// One to six timeframes, no duplicates.
    pub tfs: Vec<String>,
    /// `entry`, `exit`.
    pub events: Vec<String>,
    /// Bars before the trade time, 120 by default.
    pub window: usize,
    pub timezone: String,
}

impl Default for JournalSettings {
    fn default() -> Self {
        JournalSettings {
            auto_shots: false,
            tfs: DEFAULT_TFS.iter().map(|tf| (*tf).to_owned()).collect(),
            events: vec!["entry".to_owned()],
            window: 120,
            timezone: "local".to_owned(),
        }
    }
}

/// Bar length in seconds, the same grammar as the chart's interval parser:
/// `M5` / `5m`, `H1` / `1h`, `D1` / `1d`, and custom `90m`, `2h`, `6h`.
pub fn interval_seconds(tf: &str) -> Option<u64> {
    let text = tf.trim();
    if let Some(rest) = text.strip_prefix('M') {
        return rest.parse::<u64>().ok().filter(|n| *n > 0).map(|n| n * 60);
    }
    if let Some(rest) = text.strip_prefix('H') {
        return rest
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| n * 3600);
    }
    if let Some(rest) = text.strip_prefix('D') {
        return rest
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| n * 86_400);
    }
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let count = text[..split].parse::<u64>().ok()?;
    if count == 0 {
        return None;
    }
    match text[split..].to_ascii_lowercase().as_str() {
        "s" => Some(count),
        "m" => Some(count * 60),
        "h" => Some(count * 3_600),
        "d" => Some(count * 86_400),
        "w" => Some(count * 604_800),
        _ => None,
    }
}

impl JournalSettings {
    /// Validate a JSON value, or fall back to the defaults. The error is only
    /// for a caller that wants to refuse a save; the server keeps working.
    pub fn parse(json: &str) -> Result<Self, String> {
        let raw: JournalSettings =
            serde_json::from_str(json).map_err(|error| format!("not journal settings: {error}"))?;
        Self::validate(raw)
    }

    pub fn validate(settings: Self) -> Result<Self, String> {
        if settings.tfs.is_empty() {
            return Err("at least one timeframe is required".to_owned());
        }
        if settings.tfs.len() > MAX_TFS {
            return Err(format!("at most {MAX_TFS} timeframes"));
        }
        let mut seen = std::collections::HashSet::new();
        for tf in &settings.tfs {
            if interval_seconds(tf).is_none() {
                return Err(format!("not a timeframe: {tf}"));
            }
            if !seen.insert(tf.to_lowercase()) {
                return Err(format!("duplicate timeframe: {tf}"));
            }
        }
        if settings.events.is_empty() {
            return Err("pick at least one event".to_owned());
        }
        for event in &settings.events {
            if event != "entry" && event != "exit" {
                return Err(format!("not an event: {event}"));
            }
        }
        if settings.window == 0 || settings.window > 10_000 {
            return Err("window must be 1..10000 bars".to_owned());
        }
        Ok(settings)
    }

    /// The defaults for anything wrong, so captures never stop on bad input.
    pub fn from_kv(json: Option<&str>) -> Self {
        json.and_then(|json| Self::parse(json).ok())
            .unwrap_or_default()
    }

    pub fn captures(&self, event: &str) -> bool {
        self.auto_shots && self.events.iter().any(|name| name == event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interval_grammar_matches_the_chart() {
        assert_eq!(interval_seconds("M5"), Some(300));
        assert_eq!(interval_seconds("5m"), Some(300));
        assert_eq!(interval_seconds("H1"), Some(3_600));
        assert_eq!(interval_seconds("4H"), Some(14_400));
        assert_eq!(interval_seconds("D1"), Some(86_400));
        assert_eq!(interval_seconds("90m"), Some(5_400));
        assert_eq!(interval_seconds("2h"), Some(7_200));
        assert_eq!(interval_seconds("0m"), None);
        assert_eq!(interval_seconds("blue"), None);
    }

    #[test]
    fn defaults_are_valid_and_capture_nothing() {
        let settings = JournalSettings::default();
        assert!(!settings.auto_shots);
        assert_eq!(settings.tfs, ["M5", "M15", "H1"]);
        assert!(!settings.captures("entry"));
        assert!(JournalSettings::validate(settings).is_ok());
    }

    #[test]
    fn limits_and_duplicates_are_refused() {
        let mul = |tfs: &[&str]| JournalSettings {
            auto_shots: true,
            tfs: tfs.iter().map(|tf| (*tf).to_owned()).collect(),
            ..JournalSettings::default()
        };
        assert!(JournalSettings::validate(mul(&["M5", "m5"])).is_err());
        assert!(JournalSettings::validate(mul(&["M5", "abc"])).is_err());
        assert!(JournalSettings::validate(mul(&[])).is_err());
        assert!(
            JournalSettings::validate(mul(&["1m", "5m", "15m", "1h", "4h", "1d", "1w"])).is_err()
        );
        assert!(JournalSettings::validate(mul(&["1m", "5m", "15m", "1h", "4h", "1d"])).is_ok());
        let zero = JournalSettings {
            window: 0,
            ..JournalSettings::default()
        };
        assert!(JournalSettings::validate(zero).is_err());
    }

    #[test]
    fn bad_json_falls_back_to_the_defaults() {
        assert_eq!(
            JournalSettings::from_kv(Some("{")),
            JournalSettings::default()
        );
        let json = r#"{"autoShots":true,"tfs":["5m","2h"],"events":["entry","exit"],"window":60,"timezone":"utc"}"#;
        let settings = JournalSettings::from_kv(Some(json));
        assert!(settings.captures("exit"));
        assert_eq!(settings.tfs, ["5m", "2h"]);
    }
}

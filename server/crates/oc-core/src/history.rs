//! Pure history-reading primitives (docs/ROADMAP.md → 65.7a, 65.7, 65.9).
//!
//! Dataset kinds, timeframe folding and the seam arithmetic live here without
//! I/O; the `ocd` crate reads SQLite files and the live archive and calls
//! these functions.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatasetKind {
    LiveExtendable,
    BacktestOnly,
}

impl DatasetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LiveExtendable => "live_extendable",
            Self::BacktestOnly => "backtest_only",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "live_extendable" => Ok(Self::LiveExtendable),
            "backtest_only" => Ok(Self::BacktestOnly),
            other => Err(format!(
                "unknown dataset kind {other:?}; expected live_extendable or backtest_only"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timeframe {
    M1,
    M5,
    M15,
    M30,
    H1,
    H4,
    D1,
}

impl Timeframe {
    pub const NAMES: [&'static str; 7] = ["1m", "5m", "15m", "30m", "1h", "4h", "1d"];

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "1m" | "m1" => Ok(Self::M1),
            "5m" | "m5" => Ok(Self::M5),
            "15m" | "m15" => Ok(Self::M15),
            "30m" | "m30" => Ok(Self::M30),
            "1h" | "h1" => Ok(Self::H1),
            "4h" | "h4" => Ok(Self::H4),
            "1d" | "d1" => Ok(Self::D1),
            other => Err(format!(
                "unknown history timeframe {other:?}; expected one of {}",
                Self::NAMES.join(", ")
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::M1 => "1m",
            Self::M5 => "5m",
            Self::M15 => "15m",
            Self::M30 => "30m",
            Self::H1 => "1h",
            Self::H4 => "4h",
            Self::D1 => "1d",
        }
    }

    pub fn seconds(self) -> i64 {
        match self {
            Self::M1 => 60,
            Self::M5 => 300,
            Self::M15 => 900,
            Self::M30 => 1800,
            Self::H1 => 3600,
            Self::H4 => 14_400,
            Self::D1 => 86_400,
        }
    }
}

/// One bar returned by the history reader and stored in the history file.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ReadBar {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

/// Fold sorted M1 bars into UTC-aligned buckets. A bucket with no input bars
/// is absent, never synthesised flat.
pub fn fold_m1(bars: impl IntoIterator<Item = ReadBar>, tf_seconds: i64) -> Vec<ReadBar> {
    if tf_seconds <= 0 {
        return Vec::new();
    }
    let mut out: Vec<ReadBar> = Vec::new();
    let mut current = i64::MIN;
    for bar in bars {
        let start = bar.time - bar.time.rem_euclid(tf_seconds);
        if start == current {
            if let Some(last) = out.last_mut() {
                last.high = last.high.max(bar.high);
                last.low = last.low.min(bar.low);
                last.close = bar.close;
                last.volume += bar.volume;
            }
        } else {
            current = start;
            out.push(ReadBar {
                time: start,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
            });
        }
    }
    out
}

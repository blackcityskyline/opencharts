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

/// Seam measurement bounds (65.7): up to five days of overlap, at least one
/// day required, and offsets above 1% of the live price treated as untrusted.
pub const MAX_OVERLAP_SECONDS: i64 = 5 * 86_400;
pub const MIN_OVERLAP_SECONDS: i64 = 86_400;
pub const OFFSET_TOLERANCE_RATIO: f64 = 0.01;
pub const MIN_OVERLAP_SAMPLES: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeamOptions {
    pub max_overlap_seconds: i64,
    pub min_overlap_seconds: i64,
    pub tolerance_ratio: f64,
}

impl Default for SeamOptions {
    fn default() -> Self {
        Self {
            max_overlap_seconds: MAX_OVERLAP_SECONDS,
            min_overlap_seconds: MIN_OVERLAP_SECONDS,
            tolerance_ratio: OFFSET_TOLERANCE_RATIO,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeamMeasurement {
    pub seam_time: i64,
    pub median_offset: f64,
    pub p95_offset: f64,
    pub overlap_seconds: i64,
    pub samples: usize,
    pub adjusted: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeamComposition {
    pub bars: Vec<ReadBar>,
    pub measurement: SeamMeasurement,
}

fn median_sorted(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn p95_sorted(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let index = ((values.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(values.len() - 1);
    values[index]
}

fn shift(bar: &ReadBar, delta: f64) -> ReadBar {
    ReadBar {
        time: bar.time,
        open: bar.open + delta,
        high: bar.high + delta,
        low: bar.low + delta,
        close: bar.close + delta,
        volume: bar.volume,
    }
}

/// Measure the history-to-live offset on the overlap starting at `seam_time`
/// (at most five days), without writing anything. With `adjust`, older
/// history bars (`time < seam_time`) move by the inverse offset, and only
/// when the overlap was trusted. The live side is never changed.
pub fn compose_history(
    history: &[ReadBar],
    live: &[ReadBar],
    seam_time: i64,
    adjust: bool,
    options: &SeamOptions,
) -> SeamComposition {
    let live_by_time: std::collections::HashMap<i64, &ReadBar> =
        live.iter().map(|bar| (bar.time, bar)).collect();
    let mut common: Vec<(&ReadBar, &ReadBar)> = history
        .iter()
        .filter(|bar| bar.time >= seam_time && bar.time < seam_time + options.max_overlap_seconds)
        .filter_map(|bar| live_by_time.get(&bar.time).map(|live| (bar, *live)))
        .collect();
    common.sort_by_key(|(bar, _)| bar.time);
    let mut differences: Vec<f64> = common
        .iter()
        .map(|(history, live)| history.close - live.close)
        .collect();
    differences.sort_by(|left, right| left.total_cmp(right));
    let samples = differences.len();
    let median_offset = median_sorted(&differences);
    let mut absolute: Vec<f64> = differences.iter().map(|value| value.abs()).collect();
    absolute.sort_by(|left, right| left.total_cmp(right));
    let p95_offset = p95_sorted(&absolute);
    let overlap_seconds = if common.len() < 2 {
        0
    } else {
        let mut gaps: Vec<i64> = common
            .windows(2)
            .map(|pair| pair[1].0.time - pair[0].0.time)
            .filter(|gap| *gap > 0)
            .collect();
        gaps.sort_unstable();
        let step = if gaps.is_empty() {
            0
        } else {
            gaps[gaps.len() / 2]
        };
        let span = common
            .last()
            .expect("two")
            .0
            .time
            .saturating_sub(common[0].0.time)
            .max(0);
        if step > 0 {
            span.saturating_add(step)
        } else {
            span
        }
    };
    let mut warning = None;
    if samples < MIN_OVERLAP_SAMPLES || overlap_seconds < options.min_overlap_seconds {
        warning = Some(format!(
            "overlap has too few samples or is shorter than one day ({samples} samples, {overlap_seconds} s); offset not trusted and not adjusted"
        ));
    } else {
        let live_reference =
            common.iter().map(|(_, live)| live.close.abs()).sum::<f64>() / common.len() as f64;
        let reference = if live_reference > 0.0 {
            live_reference
        } else {
            1.0
        };
        let deviation = median_offset.abs().max(p95_offset);
        if deviation > reference * options.tolerance_ratio {
            warning = Some(format!(
                "source offset {median_offset:.6} (p95 {p95_offset:.6}) exceeds the stated tolerance {:.6} ({:.2}%)",
                reference * options.tolerance_ratio,
                options.tolerance_ratio * 100.0
            ));
        }
    }
    let adjusted = adjust && warning.is_none();
    let shift_by = if adjusted { -median_offset } else { 0.0 };
    let mut bars = Vec::new();
    bars.extend(
        history
            .iter()
            .filter(|bar| bar.time < seam_time)
            .map(|bar| {
                if adjusted {
                    shift(bar, shift_by)
                } else {
                    bar.clone()
                }
            }),
    );
    bars.extend(live.iter().filter(|bar| bar.time >= seam_time).cloned());
    bars.sort_by_key(|bar| bar.time);
    bars.dedup_by_key(|bar| bar.time);
    SeamComposition {
        bars,
        measurement: SeamMeasurement {
            seam_time,
            median_offset,
            p95_offset,
            overlap_seconds,
            samples,
            adjusted,
            warning,
        },
    }
}

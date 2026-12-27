//! Pure history quality report (docs/ROADMAP.md → 65.9).

use chrono::{DateTime, Datelike, NaiveDate, Weekday};
use serde::Serialize;

use crate::history::ReadBar;

#[derive(Clone, Debug)]
pub struct QualityOptions {
    /// A hole longer than this is reported as a gap.
    pub gap_seconds: i64,
    /// True-range window for the jump detector.
    pub atr_period: usize,
    /// A close-to-close move above this many ATRs is a jump.
    pub jump_multiple: f64,
    /// Expected minute bars on a normal trading day.
    pub expected_minutes_per_day: usize,
}

impl Default for QualityOptions {
    fn default() -> Self {
        Self {
            gap_seconds: 15 * 60,
            atr_period: 14,
            jump_multiple: 5.0,
            expected_minutes_per_day: 1440,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayCoverage {
    pub date: String,
    pub bars: usize,
    pub expected: usize,
    pub ratio: f64,
    pub weekend: bool,
    pub holiday: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityGap {
    pub from: i64,
    pub to: i64,
    pub seconds: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceJump {
    pub time: i64,
    pub move_value: f64,
    pub atr: f64,
    pub multiple: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlapComparison {
    pub samples: usize,
    pub return_correlation: Option<f64>,
    pub median_difference: f64,
    pub p95_difference: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityReport {
    pub symbol: String,
    pub bars: usize,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub coverage: Vec<DayCoverage>,
    pub gaps: Vec<QualityGap>,
    pub jumps: Vec<PriceJump>,
    pub overlap: Option<OverlapComparison>,
}

fn utc_date(ts: i64) -> NaiveDate {
    DateTime::from_timestamp(ts, 0)
        .map(|moment| moment.date_naive())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch"))
}

fn weekend(date: NaiveDate) -> bool {
    matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

fn closed_between(prev: i64, next: i64, holidays: &[NaiveDate]) -> bool {
    let mut cursor = utc_date(prev);
    let last = utc_date(next);
    loop {
        if weekend(cursor) || holidays.contains(&cursor) {
            return true;
        }
        if cursor == last {
            return false;
        }
        let Some(next_day) = cursor.succ_opt() else {
            return false;
        };
        cursor = next_day;
    }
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

fn correlation(left: &[f64], right: &[f64]) -> Option<f64> {
    if left.len() < 2 || left.len() != right.len() {
        return None;
    }
    let n = left.len() as f64;
    let mean_left = left.iter().sum::<f64>() / n;
    let mean_right = right.iter().sum::<f64>() / n;
    let mut covariance = 0.0;
    let mut variance_left = 0.0;
    let mut variance_right = 0.0;
    for (a, b) in left.iter().zip(right) {
        let da = a - mean_left;
        let db = b - mean_right;
        covariance += da * db;
        variance_left += da * da;
        variance_right += db * db;
    }
    if variance_left <= 0.0 || variance_right <= 0.0 {
        return None;
    }
    Some(covariance / (variance_left * variance_right).sqrt())
}

fn compare_overlap(history: &[&ReadBar], live: &[ReadBar]) -> Option<OverlapComparison> {
    let live_by_time: std::collections::HashMap<i64, &ReadBar> =
        live.iter().map(|bar| (bar.time, bar)).collect();
    let mut common: Vec<(&ReadBar, &ReadBar)> = history
        .iter()
        .filter_map(|bar| live_by_time.get(&bar.time).map(|live| (*bar, *live)))
        .collect();
    common.sort_by_key(|pair| pair.0.time);
    if common.is_empty() {
        return None;
    }
    let samples = common.len();
    let mut differences: Vec<f64> = common
        .iter()
        .map(|(history, live)| history.close - live.close)
        .collect();
    differences.sort_by(|a, b| a.total_cmp(b));
    let median_difference = median_sorted(&differences);
    let mut absolute: Vec<f64> = differences.iter().map(|value| value.abs()).collect();
    absolute.sort_by(|a, b| a.total_cmp(b));
    let p95_difference = p95_sorted(&absolute);
    let mut history_returns = Vec::new();
    let mut live_returns = Vec::new();
    for pair in common.windows(2) {
        let (h0, l0) = pair[0];
        let (h1, l1) = pair[1];
        if h0.time == h1.time || h0.close == 0.0 || l0.close == 0.0 {
            continue;
        }
        history_returns.push(h1.close / h0.close - 1.0);
        live_returns.push(l1.close / l0.close - 1.0);
    }
    Some(OverlapComparison {
        samples,
        return_correlation: correlation(&history_returns, &live_returns),
        median_difference,
        p95_difference,
    })
}

pub fn quality_report(
    symbol: &str,
    bars: &[ReadBar],
    live: Option<&[ReadBar]>,
    holidays: &[NaiveDate],
    options: &QualityOptions,
) -> QualityReport {
    let mut ordered: Vec<&ReadBar> = bars.iter().collect();
    ordered.sort_by_key(|bar| bar.time);
    let from = ordered.first().map(|bar| bar.time);
    let to = ordered.last().map(|bar| bar.time);

    let mut per_day: std::collections::BTreeMap<NaiveDate, usize> =
        std::collections::BTreeMap::new();
    for bar in &ordered {
        *per_day.entry(utc_date(bar.time)).or_default() += 1;
    }
    let mut coverage = Vec::new();
    if let (Some(first), Some(last)) = (from, to) {
        let mut date = utc_date(first);
        let last_date = utc_date(last);
        let mut guard = 0usize;
        while date <= last_date && guard < 100_000 {
            let is_weekend = weekend(date);
            let is_holiday = holidays.contains(&date);
            let expected = if is_weekend || is_holiday {
                0
            } else {
                options.expected_minutes_per_day
            };
            let count = per_day.get(&date).copied().unwrap_or(0);
            coverage.push(DayCoverage {
                date: date.format("%Y-%m-%d").to_string(),
                bars: count,
                expected,
                ratio: if expected == 0 {
                    0.0
                } else {
                    count as f64 / expected as f64
                },
                weekend: is_weekend,
                holiday: is_holiday,
            });
            let Some(next) = date.succ_opt() else {
                break;
            };
            date = next;
            guard += 1;
        }
    }

    let mut gaps = Vec::new();
    for pair in ordered.windows(2) {
        let prev = pair[0];
        let next = pair[1];
        let missing = next.time - prev.time - 60;
        if missing <= options.gap_seconds {
            continue;
        }
        if closed_between(prev.time, next.time, holidays) {
            continue;
        }
        gaps.push(QualityGap {
            from: prev.time + 60,
            to: next.time,
            seconds: missing,
        });
    }

    let mut jumps = Vec::new();
    let mut true_ranges: std::collections::VecDeque<f64> =
        std::collections::VecDeque::with_capacity(options.atr_period + 1);
    let mut previous_close: Option<f64> = None;
    for bar in &ordered {
        let true_range = match previous_close {
            Some(previous) => (bar.high - bar.low)
                .max((bar.high - previous).abs())
                .max((bar.low - previous).abs()),
            None => bar.high - bar.low,
        };
        if let Some(previous) = previous_close {
            if options.atr_period > 0 && true_ranges.len() >= options.atr_period {
                let atr = true_ranges.iter().sum::<f64>() / true_ranges.len() as f64;
                let movement = bar.close - previous;
                if atr > 0.0 && movement.abs() > options.jump_multiple * atr {
                    jumps.push(PriceJump {
                        time: bar.time,
                        move_value: movement,
                        atr,
                        multiple: movement.abs() / atr,
                    });
                }
            }
        }
        previous_close = Some(bar.close);
        if options.atr_period > 0 {
            true_ranges.push_back(true_range);
            while true_ranges.len() > options.atr_period {
                true_ranges.pop_front();
            }
        }
    }

    let overlap = live.and_then(|live| compare_overlap(&ordered, live));
    QualityReport {
        symbol: symbol.to_owned(),
        bars: ordered.len(),
        from,
        to,
        coverage,
        gaps,
        jumps,
        overlap,
    }
}

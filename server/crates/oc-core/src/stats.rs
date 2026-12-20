//! Range statistics over archive bars (docs/ROADMAP.md → 38.4 and 48.2).
//!
//! Pure: the caller reads M1 bars from the archive and hands them over with a
//! [`Spec`] describing the dates, the timezone, the session, the filters, the
//! metric, the unit, the grouping and the aggregates. The session's own zone
//! decides its windows (38.1); the reporting zone decides which calendar day a
//! bar belongs to, so "Wednesday" means Wednesday for the person reading the
//! table.
//!
//! A *bucket* is one group on one local date for one symbol: every M1 bar
//! inside it folds into one value of the chosen metric. A bucket with no bars is
//! not zero. For `session_hour` grouping the day is incomplete, so the bucket is
//! absent and counted in `skipped`; every aggregate then has one fewer day.
//!
//! `summarize` is the 38.4 shape, and is itself built on [`query`]: one symbol,
//! `group_by: SessionHour`, `metric: Range`, `unit: Price`, the four aggregates
//! the old table showed.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike, Utc, Weekday};
pub use chrono_tz::Tz;
use serde::Serialize;

use crate::sessions::Session;

/// The largest number of aggregate cells one response may carry.
pub const CELL_CAP: usize = 10_000;

const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

/// The day that produced an extreme.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DayValue {
    pub date: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HourStats {
    pub hour: u32,
    pub days: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
    pub min_day: DayValue,
    pub max_day: DayValue,
}

#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub hours: Vec<HourStats>,
    pub skipped: usize,
}

/// `"Europe/London"` → a zone; an unknown name is the caller's 400.
pub fn timezone(value: &str) -> Result<Tz, String> {
    value
        .parse()
        .map_err(|_| format!("unknown timezone {value:?}"))
}

/// What one bucket's bars fold into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// High − low.
    Range,
    /// The widest of high − low, |high − previous close|, |low − previous close|.
    TrueRange,
    /// Close − open, signed.
    OpenToClose,
    /// High − open.
    HighFromOpen,
    /// Open − low.
    LowFromOpen,
    /// |close − open|.
    AbsReturn,
    /// The sum of the bars' volume.
    Volume,
}

impl Metric {
    pub const NAMES: [&'static str; 7] = [
        "range",
        "true_range",
        "open_to_close",
        "high_from_open",
        "low_from_open",
        "abs_return",
        "volume",
    ];

    pub fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "range" => Self::Range,
            "true_range" => Self::TrueRange,
            "open_to_close" => Self::OpenToClose,
            "high_from_open" => Self::HighFromOpen,
            "low_from_open" => Self::LowFromOpen,
            "abs_return" => Self::AbsReturn,
            "volume" => Self::Volume,
            other => {
                return Err(format!(
                    "unknown metric {other:?}; expected one of {}",
                    Self::NAMES.join(", ")
                ))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Range => "range",
            Self::TrueRange => "true_range",
            Self::OpenToClose => "open_to_close",
            Self::HighFromOpen => "high_from_open",
            Self::LowFromOpen => "low_from_open",
            Self::AbsReturn => "abs_return",
            Self::Volume => "volume",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Price,
    Ticks,
    Pips,
    /// Percent of the bucket's open. Not applied to `Volume`, which is a count.
    Percent,
}

impl Unit {
    pub const NAMES: [&'static str; 4] = ["price", "ticks", "pips", "percent"];

    pub fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "price" => Self::Price,
            "ticks" => Self::Ticks,
            "pips" => Self::Pips,
            "percent" => Self::Percent,
            other => {
                return Err(format!(
                    "unknown unit {other:?}; expected one of {}",
                    Self::NAMES.join(", ")
                ))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Price => "price",
            Self::Ticks => "ticks",
            Self::Pips => "pips",
            Self::Percent => "percent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    /// Elapsed hour inside `filters.session`; the session is required.
    SessionHour,
    /// Local hour 0–23 in the reporting timezone.
    ClockHour,
    Weekday,
    Month,
    Day,
    Symbol,
}

impl GroupBy {
    pub const NAMES: [&'static str; 6] = [
        "session_hour",
        "clock_hour",
        "weekday",
        "month",
        "day",
        "symbol",
    ];

    pub fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "session_hour" => Self::SessionHour,
            "clock_hour" => Self::ClockHour,
            "weekday" => Self::Weekday,
            "month" => Self::Month,
            "day" => Self::Day,
            "symbol" => Self::Symbol,
            other => {
                return Err(format!(
                    "unknown group_by {other:?}; expected one of {}",
                    Self::NAMES.join(", ")
                ))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SessionHour => "session_hour",
            Self::ClockHour => "clock_hour",
            Self::Weekday => "weekday",
            Self::Month => "month",
            Self::Day => "day",
            Self::Symbol => "symbol",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregate {
    Count,
    Min,
    Max,
    Mean,
    Median,
    P10,
    P25,
    P75,
    P90,
    /// Population standard deviation (divides by n, so a single day is zero).
    Stddev,
}

impl Aggregate {
    pub const NAMES: [&'static str; 10] = [
        "count", "min", "max", "mean", "median", "p10", "p25", "p75", "p90", "stddev",
    ];

    pub fn parse(value: &str) -> Result<Self, String> {
        Ok(match value {
            "count" => Self::Count,
            "min" => Self::Min,
            "max" => Self::Max,
            "mean" => Self::Mean,
            "median" => Self::Median,
            "p10" => Self::P10,
            "p25" => Self::P25,
            "p75" => Self::P75,
            "p90" => Self::P90,
            "stddev" => Self::Stddev,
            other => {
                return Err(format!(
                    "unknown aggregate {other:?}; expected one of {}",
                    Self::NAMES.join(", ")
                ))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Min => "min",
            Self::Max => "max",
            Self::Mean => "mean",
            Self::Median => "median",
            Self::P10 => "p10",
            Self::P25 => "p25",
            Self::P75 => "p75",
            Self::P90 => "p90",
            Self::Stddev => "stddev",
        }
    }
}

/// One symbol's M1 bars, already chronological, plus the quote's decimals for
/// the tick and pip units.
#[derive(Debug, Clone)]
pub struct SymbolBars {
    pub symbol: String,
    pub decimals: u32,
    pub bars: Vec<Bar>,
}

#[derive(Debug, Clone)]
pub struct Spec {
    /// First local date, inclusive.
    pub from: NaiveDate,
    /// Last local date, exclusive.
    pub to: NaiveDate,
    pub tz: Tz,
    pub session: Option<Session>,
    /// Absent means every weekday.
    pub weekdays: Option<Vec<Weekday>>,
    /// `[from, to)` over session hours when a session is set, else clock hours.
    pub hours: Option<(u32, u32)>,
    /// Local dates to leave out, such as holidays or high-impact event days.
    pub exclude_days: Vec<NaiveDate>,
    pub metric: Metric,
    pub unit: Unit,
    pub group_by: GroupBy,
    pub aggregates: Vec<Aggregate>,
    /// Return the days behind the minimum and the maximum.
    pub with_days: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupRow {
    pub key: String,
    /// The elapsed session hour when `group_by` is `session_hour`.
    pub hour: Option<u32>,
    /// How many days (date/symbol buckets) the aggregates are over.
    pub buckets: usize,
    pub aggregates: Vec<(Aggregate, f64)>,
    pub min_day: Option<DayValue>,
    pub max_day: Option<DayValue>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub groups: Vec<GroupRow>,
    pub skipped: usize,
    pub truncated: bool,
    /// `groups × (aggregates + days)`, after any truncation.
    pub cells: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GroupKey {
    ordinal: i64,
    key: String,
    hour: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
    true_range: f64,
}

/// `10^-d`, parsed once instead of `10 ** -d` (which drifts in floating point).
fn tick_size(decimals: u32) -> f64 {
    10_f64.powi(-(decimals as i32))
}

/// One pip is ten ticks on a 3- or 5-decimal quote (FX convention).
fn pip_size(decimals: u32) -> f64 {
    if decimals >= 3 {
        10.0 * tick_size(decimals)
    } else {
        tick_size(decimals)
    }
}

/// Local date, clock hour and elapsed session hour of one instant.
type Located = (NaiveDate, u32, Option<u32>);

fn locate(spec: &Spec, ts: i64) -> Option<Located> {
    let local = DateTime::<Utc>::from_timestamp(ts, 0)?.with_timezone(&spec.tz);
    let session_hour = spec
        .session
        .as_ref()
        .and_then(|session| session.hour_of(ts));
    Some((local.date_naive(), local.hour(), session_hour))
}

fn wanted(spec: &Spec, date: NaiveDate, clock: u32, session_hour: Option<u32>) -> bool {
    if date < spec.from || date >= spec.to {
        return false;
    }
    if spec.exclude_days.contains(&date) {
        return false;
    }
    if let Some(weekdays) = &spec.weekdays {
        if !weekdays.contains(&date.weekday()) {
            return false;
        }
    }
    // Inside the session or not at all, so a session-hour bucket cannot borrow
    // bars from outside the window.
    if spec.session.is_some() && session_hour.is_none() {
        return false;
    }
    match spec.hours {
        Some((from, to)) => {
            let hour = if spec.session.is_some() {
                session_hour
            } else {
                Some(clock)
            };
            hour.is_some_and(|hour| hour >= from && hour < to)
        }
        None => true,
    }
}

/// The UTC spans a query can want a bar from (49.2): one per local date that
/// passes the weekday and excluded-day filters, trimmed to the session's
/// elapsed hours when a session and an hour filter are set.
///
/// This is a **superset** and must be: the per-bar [`wanted`] filter still
/// decides, so a span that is a minute too wide cannot change a result, while
/// one that is too narrow would drop a bar. The caller reads only these spans
/// instead of the whole range — a year of Wednesdays is 52 local days, not 365.
pub fn windows(spec: &Spec) -> Vec<(i64, i64)> {
    let mut spans = Vec::new();
    let mut date = spec.from;
    while date < spec.to {
        let accepted = !spec.exclude_days.contains(&date)
            && spec
                .weekdays
                .as_ref()
                .is_none_or(|weekdays| weekdays.contains(&date.weekday()));
        if accepted {
            let (start, end) = match &spec.session {
                // `hour_of` counts elapsed hours from this instant, so an hour
                // filter is exact arithmetic. No session: keep the whole local
                // day, since a clock hour is a wall-clock hour and DST bends it.
                Some(session) => {
                    let (start, end) = session.window(date);
                    match spec.hours {
                        Some((from, to)) => (
                            start + i64::from(from) * 3_600,
                            end.min(start + i64::from(to) * 3_600),
                        ),
                        None => (start, end),
                    }
                }
                None => (
                    local_midnight(spec.tz, date),
                    local_midnight(spec.tz, next_day(date)),
                ),
            };
            if end > start {
                spans.push((start, end));
            }
        }
        date = next_day(date);
    }
    spans
}

fn next_day(date: NaiveDate) -> NaiveDate {
    date.succ_opt().unwrap_or(date)
}

/// Local midnight as a UTC instant. A zone can skip midnight on a DST change;
/// the first existing instant of the day is then the boundary, which keeps the
/// span a superset of the day.
fn local_midnight(tz: Tz, date: NaiveDate) -> i64 {
    let midnight = date.and_hms_opt(0, 0, 0).expect("midnight");
    // Walk local minutes from midnight until the zone resolves one. A DST gap
    // is minutes or hours (30 min on Lord Howe, a whole skipped day in Samoa),
    // so a bounded minute scan finds the first existing local instant without
    // guessing the gap size.
    let limit = midnight + chrono::Duration::days(2);
    let mut candidate = midnight;
    while candidate < limit {
        match tz.from_local_datetime(&candidate) {
            chrono::LocalResult::Single(at) => return at.timestamp(),
            chrono::LocalResult::Ambiguous(earlier, _) => return earlier.timestamp(),
            chrono::LocalResult::None => {
                candidate += chrono::Duration::minutes(1);
            }
        }
    }
    // Every real zone resolves within a day of local time.
    midnight.and_utc().timestamp()
}

fn group_key(
    spec: &Spec,
    symbol: &str,
    date: NaiveDate,
    clock: u32,
    session_hour: Option<u32>,
) -> Option<GroupKey> {
    Some(match spec.group_by {
        GroupBy::SessionHour => {
            let hour = session_hour?;
            GroupKey {
                ordinal: i64::from(hour),
                key: format!("{}:{hour}", spec.session.as_ref()?.id),
                hour: Some(hour),
            }
        }
        GroupBy::ClockHour => GroupKey {
            ordinal: i64::from(clock),
            key: clock.to_string(),
            hour: None,
        },
        GroupBy::Weekday => {
            let index = date.weekday().num_days_from_monday();
            GroupKey {
                ordinal: i64::from(index),
                key: WEEKDAYS[index as usize].to_owned(),
                hour: None,
            }
        }
        GroupBy::Month => GroupKey {
            ordinal: i64::from(date.year()) * 100 + i64::from(date.month()),
            key: date.format("%Y-%m").to_string(),
            hour: None,
        },
        GroupBy::Day => GroupKey {
            ordinal: i64::from(date.num_days_from_ce()),
            key: date.format("%Y-%m-%d").to_string(),
            hour: None,
        },
        GroupBy::Symbol => GroupKey {
            ordinal: 0,
            key: symbol.to_owned(),
            hour: None,
        },
    })
}

fn metric_value(metric: Metric, bucket: &Bucket) -> f64 {
    match metric {
        Metric::Range => bucket.high - bucket.low,
        Metric::TrueRange => bucket.true_range,
        Metric::OpenToClose => bucket.close - bucket.open,
        Metric::HighFromOpen => bucket.high - bucket.open,
        Metric::LowFromOpen => bucket.open - bucket.low,
        Metric::AbsReturn => (bucket.close - bucket.open).abs(),
        Metric::Volume => bucket.volume,
    }
}

fn convert(value: f64, unit: Unit, decimals: u32, open: f64) -> f64 {
    match unit {
        Unit::Price => value,
        Unit::Ticks => value / tick_size(decimals),
        Unit::Pips => value / pip_size(decimals),
        Unit::Percent => {
            if open == 0.0 {
                0.0
            } else {
                value / open * 100.0
            }
        }
    }
}

/// `values` is sorted by value, then by date.
fn percentile(values: &[(NaiveDate, f64)], percent: f64) -> f64 {
    let count = values.len();
    if count == 0 {
        return 0.0;
    }
    if count == 1 {
        return values[0].1;
    }
    let rank = percent / 100.0 * (count - 1) as f64;
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;
    let weight = rank - lower as f64;
    values[lower].1 * (1.0 - weight) + values[upper].1 * weight
}

fn aggregate(kind: Aggregate, values: &[(NaiveDate, f64)]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mean = || values.iter().map(|(_, value)| value).sum::<f64>() / values.len() as f64;
    match kind {
        Aggregate::Count => values.len() as f64,
        Aggregate::Min => values[0].1,
        Aggregate::Max => values[values.len() - 1].1,
        Aggregate::Mean => mean(),
        Aggregate::Median => percentile(values, 50.0),
        Aggregate::P10 => percentile(values, 10.0),
        Aggregate::P25 => percentile(values, 25.0),
        Aggregate::P75 => percentile(values, 75.0),
        Aggregate::P90 => percentile(values, 90.0),
        Aggregate::Stddev => {
            let mean = mean();
            let variance = values
                .iter()
                .map(|(_, value)| (value - mean).powi(2))
                .sum::<f64>()
                / values.len() as f64;
            variance.sqrt()
        }
    }
}

/// The first (oldest) day that produced `value`. `values` is sorted by value
/// then date, so the first match is the oldest.
fn day_of(values: &[(NaiveDate, f64)], value: f64) -> DayValue {
    let (date, _) = values
        .iter()
        .find(|(_, candidate)| *candidate == value)
        .expect("the extreme is one of the values");
    DayValue {
        date: date.format("%Y-%m-%d").to_string(),
        value,
    }
}

/// Fold `symbols` per group; the caller turns the result into its API shape.
pub fn query(symbols: &[SymbolBars], spec: &Spec) -> Result<Report, String> {
    if spec.group_by == GroupBy::SessionHour && spec.session.is_none() {
        return Err("group_by session_hour needs filters.session".to_owned());
    }
    let aggregates = if spec.aggregates.is_empty() {
        vec![Aggregate::Count]
    } else {
        spec.aggregates.clone()
    };

    let mut buckets: BTreeMap<(GroupKey, NaiveDate, usize), Bucket> = BTreeMap::new();
    for (index, symbol) in symbols.iter().enumerate() {
        let mut ordered: Vec<&Bar> = symbol.bars.iter().collect();
        ordered.sort_by_key(|bar| bar.time);
        let mut previous_close: Option<f64> = None;
        // (date, clock hour, session hour) changes once an hour, so the timezone
        // conversion, the filter and the key are computed per hour, not per bar.
        let mut memo: Option<(Located, Option<GroupKey>)> = None;
        for bar in ordered {
            let true_range = match previous_close {
                Some(previous) => (bar.high - bar.low)
                    .max((bar.high - previous).abs())
                    .max((bar.low - previous).abs()),
                None => bar.high - bar.low,
            };
            previous_close = Some(bar.close);
            let Some(found) = locate(spec, bar.time) else {
                continue;
            };
            let (date, key) = match &memo {
                Some((location, key)) if *location == found => (found.0, key.clone()),
                _ => {
                    let key = wanted(spec, found.0, found.1, found.2)
                        .then(|| group_key(spec, &symbol.symbol, found.0, found.1, found.2))
                        .flatten();
                    memo = Some((found, key.clone()));
                    (found.0, key)
                }
            };
            let Some(key) = key else {
                continue;
            };
            buckets
                .entry((key, date, index))
                .and_modify(|bucket| {
                    bucket.high = bucket.high.max(bar.high);
                    bucket.low = bucket.low.min(bar.low);
                    bucket.close = bar.close;
                    bucket.volume += bar.volume;
                    bucket.true_range = bucket.true_range.max(true_range);
                })
                .or_insert(Bucket {
                    open: bar.open,
                    high: bar.high,
                    low: bar.low,
                    close: bar.close,
                    volume: bar.volume,
                    true_range,
                });
        }
    }

    let mut by_group: BTreeMap<GroupKey, Vec<(NaiveDate, f64)>> = BTreeMap::new();
    for ((key, date, index), bucket) in &buckets {
        let mut value = metric_value(spec.metric, bucket);
        if spec.metric != Metric::Volume && spec.unit != Unit::Price {
            value = convert(value, spec.unit, symbols[*index].decimals, bucket.open);
        }
        by_group
            .entry(key.clone())
            .or_default()
            .push((*date, value));
    }

    let columns = aggregates.len().max(1) + if spec.with_days { 2 } else { 0 };
    // When the columns alone exceed the cap no group fits; `cap` is then zero,
    // not one, so the response can never carry more than CELL_CAP cells.
    let cap = CELL_CAP / columns;
    let truncated = by_group.len() > cap;
    let groups: Vec<GroupRow> = by_group
        .into_iter()
        .take(cap)
        .map(|(key, mut values)| {
            values.sort_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)));
            let extreme = |first: bool| {
                let pair = if first { values.first() } else { values.last() };
                pair.map(|(_, value)| day_of(&values, *value))
            };
            GroupRow {
                key: key.key,
                hour: key.hour,
                buckets: values.len(),
                aggregates: aggregates
                    .iter()
                    .map(|kind| (*kind, aggregate(*kind, &values)))
                    .collect(),
                min_day: if spec.with_days { extreme(true) } else { None },
                max_day: if spec.with_days { extreme(false) } else { None },
            }
        })
        .collect();

    // Missing session hours are counted before truncation, so `skipped` still
    // describes the requested range.
    let skipped = if spec.group_by == GroupBy::SessionHour {
        let present: HashSet<(NaiveDate, u32)> = buckets
            .keys()
            .filter_map(|(key, date, _)| key.hour.map(|hour| (*date, hour)))
            .collect();
        skipped_hours(spec, &present)
    } else {
        0
    };

    Ok(Report {
        cells: groups.len() * columns,
        groups,
        skipped,
        truncated,
    })
}

fn skipped_hours(spec: &Spec, present: &HashSet<(NaiveDate, u32)>) -> usize {
    let Some(session) = &spec.session else {
        return 0;
    };
    let mut skipped = 0;
    let mut date = spec.from;
    while date < spec.to {
        let accepted = !spec.exclude_days.contains(&date)
            && spec
                .weekdays
                .as_ref()
                .is_none_or(|weekdays| weekdays.contains(&date.weekday()));
        if accepted {
            let (start, end) = session.window(date);
            let hours = ((end - start + 3_599) / 3_600).max(0) as u32;
            for hour in 0..hours {
                let within = spec
                    .hours
                    .is_none_or(|(from, to)| hour >= from && hour < to);
                if within && !present.contains(&(date, hour)) {
                    skipped += 1;
                }
            }
        }
        date = match date.succ_opt() {
            Some(next) => next,
            None => break,
        };
    }
    skipped
}

/// The 38.4 table: one row per elapsed session hour over `[from, to)`.
pub fn summarize(
    bars: &[Bar],
    session: &Session,
    from: NaiveDate,
    to: NaiveDate,
    weekday: Option<Weekday>,
    tz: Tz,
) -> Summary {
    let spec = Spec {
        from,
        to,
        tz,
        session: Some(session.clone()),
        weekdays: weekday.map(|day| vec![day]),
        hours: None,
        exclude_days: Vec::new(),
        metric: Metric::Range,
        unit: Unit::Price,
        group_by: GroupBy::SessionHour,
        aggregates: vec![
            Aggregate::Count,
            Aggregate::Min,
            Aggregate::Max,
            Aggregate::Mean,
            Aggregate::Median,
        ],
        with_days: true,
    };
    let symbols = [SymbolBars {
        symbol: String::new(),
        decimals: 0,
        bars: bars.to_vec(),
    }];
    let report = query(&symbols, &spec).expect("the session is present");
    let value = |row: &GroupRow, kind: Aggregate| {
        row.aggregates
            .iter()
            .find(|(candidate, _)| *candidate == kind)
            .map(|(_, value)| *value)
            .unwrap_or(0.0)
    };
    Summary {
        hours: report
            .groups
            .iter()
            .map(|row| HourStats {
                hour: row.hour.expect("session_hour sets the hour"),
                days: row.buckets,
                min: value(row, Aggregate::Min),
                max: value(row, Aggregate::Max),
                mean: value(row, Aggregate::Mean),
                median: value(row, Aggregate::Median),
                min_day: row.min_day.clone().expect("with_days"),
                max_day: row.max_day.clone().expect("with_days"),
            })
            .collect(),
        skipped: report.skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(value: &str) -> NaiveDate {
        NaiveDate::parse_from_str(value, "%Y-%m-%d").expect("date")
    }

    fn bar(time: i64, open: f64, high: f64, low: f64, close: f64) -> Bar {
        Bar {
            time,
            open,
            high,
            low,
            close,
            volume: 1.0,
        }
    }

    fn midnight(value: &str) -> i64 {
        date(value)
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp()
    }

    fn spec(date_from: &str, date_to: &str, group_by: GroupBy, tz: Tz) -> Spec {
        Spec {
            from: date(date_from),
            to: date(date_to),
            tz,
            session: None,
            weekdays: None,
            hours: None,
            exclude_days: Vec::new(),
            metric: Metric::Range,
            unit: Unit::Price,
            group_by,
            aggregates: vec![
                Aggregate::Count,
                Aggregate::Min,
                Aggregate::Max,
                Aggregate::Mean,
            ],
            with_days: false,
        }
    }

    fn one_day() -> SymbolBars {
        // Two bars on 2026-01-07 00:00–00:02 UTC: range 2.0 then 0.5.
        SymbolBars {
            symbol: "EURUSD".to_owned(),
            decimals: 5,
            bars: vec![
                bar(midnight("2026-01-07"), 1.0, 3.0, 1.0, 2.5),
                bar(midnight("2026-01-07") + 60, 2.5, 3.0, 2.5, 3.0),
            ],
        }
    }

    #[test]
    fn an_even_set_takes_the_mean_of_the_middle_two() {
        let values = vec![
            (date("2026-01-05"), 1.0),
            (date("2026-01-06"), 2.0),
            (date("2026-01-07"), 3.0),
            (date("2026-01-08"), 4.0),
        ];
        assert_eq!(aggregate(Aggregate::Median, &values), 2.5);
        assert_eq!(aggregate(Aggregate::Min, &values), 1.0);
        assert_eq!(aggregate(Aggregate::Max, &values), 4.0);
        assert_eq!(aggregate(Aggregate::Mean, &values), 2.5);
        assert_eq!(aggregate(Aggregate::Count, &values), 4.0);
        // Linear interpolation between ranks.
        assert!((aggregate(Aggregate::P25, &values) - 1.75).abs() < 1e-12);
        assert!((aggregate(Aggregate::P90, &values) - 3.7).abs() < 1e-12);
        // Population standard deviation of 1,2,3,4.
        assert!((aggregate(Aggregate::Stddev, &values) - 1.118_033_988_749_895).abs() < 1e-12);
    }

    #[test]
    fn a_bucket_folds_its_bars_and_the_unit_converts() {
        let mut spec = spec("2026-01-07", "2026-01-08", GroupBy::ClockHour, Tz::UTC);
        let report = query(&[one_day()], &spec).expect("query");
        assert_eq!(report.groups.len(), 1);
        let row = &report.groups[0];
        assert_eq!(row.key, "0");
        assert_eq!(row.buckets, 1);
        let value = |kind: Aggregate| {
            row.aggregates
                .iter()
                .find(|(candidate, _)| *candidate == kind)
                .unwrap()
                .1
        };
        // High 3.0, low 1.0, so range is 2.0 for the whole hour.
        assert_eq!(value(Aggregate::Max), 2.0);
        assert_eq!(value(Aggregate::Count), 1.0);

        spec.unit = Unit::Pips;
        let pips = query(&[one_day()], &spec).expect("query");
        assert!((pips.groups[0].aggregates[3].1 - 20_000.0).abs() < 1e-6);

        spec.metric = Metric::OpenToClose;
        let body = query(&[one_day()], &spec).expect("query");
        // Open 1.0, close 3.0 → 2.0 price = 20000 pips.
        assert!((body.groups[0].aggregates[3].1 - 20_000.0).abs() < 1e-6);

        spec.unit = Unit::Percent;
        let percent = query(&[one_day()], &spec).expect("query");
        // 2.0 / open 1.0 × 100.
        assert!((percent.groups[0].aggregates[3].1 - 200.0).abs() < 1e-9);
    }

    #[test]
    fn true_range_uses_the_previous_bar() {
        let symbol = SymbolBars {
            symbol: "EURUSD".to_owned(),
            decimals: 5,
            bars: vec![
                bar(midnight("2026-01-07"), 1.0, 1.0, 1.0, 1.0),
                // Opens with a gap: the true range is the gap to the previous close.
                bar(midnight("2026-01-07") + 60, 1.5, 1.6, 1.5, 1.6),
            ],
        };
        let mut spec = spec("2026-01-07", "2026-01-08", GroupBy::ClockHour, Tz::UTC);
        spec.metric = Metric::TrueRange;
        let report = query(&[symbol], &spec).expect("query");
        assert!((report.groups[0].aggregates[3].1 - 0.6).abs() < 1e-12);
    }

    #[test]
    fn a_midnight_skipped_by_dst_starts_at_the_first_existing_local_instant() {
        let tz: Tz = "Asia/Beirut".parse().expect("tz");
        // Beirut skips 00:00 on 2024-03-31: the first local instant is 01:00
        // EEST, which is 22:00 UTC on 2024-03-30 (UTC+3 after the jump).
        let start = local_midnight(tz, date("2024-03-31"));
        let expected = Utc
            .with_ymd_and_hms(2024, 3, 30, 22, 0, 0)
            .single()
            .expect("instant")
            .timestamp();
        assert_eq!(start, expected);
        let mut spec = spec("2024-03-31", "2024-04-01", GroupBy::ClockHour, tz);
        spec.weekdays = None;
        let spans = windows(&spec);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].0, expected);
        let end = Utc
            .with_ymd_and_hms(2024, 3, 31, 21, 0, 0)
            .single()
            .expect("instant")
            .timestamp();
        assert_eq!(spans[0].1, end);
        assert_eq!(
            (spans[0].1 - spans[0].0) / 3_600,
            23,
            "the local day has 23 hours"
        );
    }

    #[test]
    fn the_clock_hour_follows_the_zone_and_its_dst_change() {
        let mut bars = Vec::new();
        for start in [midnight("2026-03-28"), midnight("2026-10-24")] {
            for minute in 0..(60 * 48) {
                let time = start + minute * 60;
                bars.push(bar(time, 1.0, 1.0, 1.0, 1.0));
            }
        }
        let symbol = SymbolBars {
            symbol: "EURUSD".to_owned(),
            decimals: 5,
            bars,
        };
        let tz: Tz = "Europe/London".parse().unwrap();
        // Spring forward: 01:00 local does not exist, so 23 clock hours.
        let spring = query(
            std::slice::from_ref(&symbol),
            &spec("2026-03-29", "2026-03-30", GroupBy::ClockHour, tz),
        )
        .expect("query");
        assert_eq!(spring.groups.len(), 23);
        // Fall back: 01:00 local happens twice, but both fall in hour 1.
        let autumn = query(
            &[symbol],
            &spec("2026-10-25", "2026-10-26", GroupBy::ClockHour, tz),
        )
        .expect("query");
        assert_eq!(autumn.groups.len(), 24);
    }

    #[test]
    fn the_cell_cap_truncates_and_says_so() {
        let start = midnight("2000-01-01");
        let mut bars = Vec::new();
        for day in 0..12_000_i64 {
            bars.push(bar(start + day * 86_400, 1.0, 1.5, 1.0, 1.4));
        }
        let symbol = SymbolBars {
            symbol: "EURUSD".to_owned(),
            decimals: 5,
            bars,
        };
        let mut spec = spec("2000-01-01", "2050-01-01", GroupBy::Day, Tz::UTC);
        spec.aggregates = vec![Aggregate::Count];
        let report = query(&[symbol], &spec).expect("query");
        assert!(report.truncated);
        assert_eq!(report.groups.len(), CELL_CAP);
        assert_eq!(report.cells, CELL_CAP);

        // Twelve columns cost twelve cells per group, so the cap bites sooner.
        spec.aggregates = Aggregate::NAMES
            .iter()
            .map(|name| Aggregate::parse(name).unwrap())
            .collect();
        spec.with_days = true;
        let wide = query(&[one_day()], &spec).expect("query");
        assert!(!wide.truncated, "one group is far below the cap");
        assert_eq!(wide.cells, 12);
    }

    #[test]
    fn the_cell_cap_holds_when_one_group_has_more_columns_than_the_cap() {
        let mut spec = spec("2026-01-07", "2026-01-08", GroupBy::ClockHour, Tz::UTC);
        spec.aggregates = vec![Aggregate::Mean; CELL_CAP + 2];
        spec.with_days = true;
        let report = query(&[one_day()], &spec).expect("query");
        assert!(
            report.cells <= CELL_CAP,
            "{} cells exceed the {CELL_CAP} cap",
            report.cells
        );
        assert_eq!(
            report.groups.len(),
            0,
            "a group wider than the cap cannot fit"
        );
        assert!(
            report.truncated,
            "the dropped group must be reported as truncated"
        );
    }

    #[test]
    fn windows_are_a_disjoint_superset_of_a_year_of_wednesdays() {
        let london =
            Session::new("london", "London", "08:00", "17:00", "Europe/London").expect("session");
        let mut spec = spec("2026-01-01", "2027-01-01", GroupBy::SessionHour, Tz::UTC);
        spec.session = Some(london.clone());
        spec.weekdays = Some(vec![Weekday::Wed]);
        spec.hours = Some((2, 6));

        let spans = windows(&spec);
        assert_eq!(spans.len(), 52, "one span per Wednesday");
        for pair in spans.windows(2) {
            assert!(pair[0].1 <= pair[1].0, "spans are ordered and disjoint");
        }
        for (start, end) in &spans {
            assert_eq!(
                (end - start) / 3_600,
                4,
                "elapsed hours 2..6 are four hours"
            );
            // Every minute in the span is a wanted bar: an hour of the session
            // on a Wednesday.
            for offset in [0, 1_800, end - start - 60] {
                let at = start + offset;
                let date = DateTime::<Utc>::from_timestamp(at, 0)
                    .expect("timestamp")
                    .with_timezone(&Tz::UTC)
                    .date_naive();
                let hour = london.hour_of(at).expect("inside the session");
                assert!(wanted(&spec, date, 0, Some(hour)), "minute {at}");
            }
            // The minute after the span is the sixth session hour, filtered out.
            let hour = london.hour_of(*end).expect("still inside the session");
            assert_eq!(hour, 6);
        }
    }

    #[test]
    fn session_hour_grouping_needs_a_session() {
        let mut spec = spec("2026-01-07", "2026-01-08", GroupBy::SessionHour, Tz::UTC);
        spec.session = None;
        assert!(query(&[one_day()], &spec).is_err());
    }
}

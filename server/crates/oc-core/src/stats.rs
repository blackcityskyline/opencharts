//! Range statistics by session hour (docs/ROADMAP.md → 38.4).
//!
//! Pure: the caller reads M1 bars from the archive and hands them over with the
//! session, the date range, a weekday filter and the reporting timezone. The
//! session's own zone decides its windows (38.1); the reporting zone decides
//! which calendar day a bar belongs to, so "Wednesday" means Wednesday for the
//! person reading the table.
//!
//! A bucket is one elapsed hour of a session on one local date. Its value is
//! the high–low range of every M1 bar inside it. A bucket with no bars is not
//! zero: the day is incomplete, so it is excluded and counted in `skipped`.

use chrono::{DateTime, Datelike, NaiveDate, Utc, Weekday};
pub use chrono_tz::Tz;
use serde::Serialize;

use crate::sessions::Session;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub time: i64,
    pub high: f64,
    pub low: f64,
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

fn local_date(ts: i64, tz: Tz) -> Option<NaiveDate> {
    DateTime::<Utc>::from_timestamp(ts, 0).map(|utc| utc.with_timezone(&tz).date_naive())
}

fn stats(hour: u32, mut values: Vec<(NaiveDate, f64)>) -> HourStats {
    values.sort_by(|left, right| left.1.total_cmp(&right.1));
    let count = values.len();
    let total: f64 = values.iter().map(|(_, value)| value).sum();
    let middle = count / 2;
    let median = if count.is_multiple_of(2) {
        (values[middle - 1].1 + values[middle].1) / 2.0
    } else {
        values[middle].1
    };
    let first = values.first().expect("a bucket with a value").1;
    let last = values.last().expect("a bucket with a value").1;
    let day = |value: f64| -> DayValue {
        // The first day that produced the extreme, oldest first.
        let (date, _) = values
            .iter()
            .find(|(_, candidate)| *candidate == value)
            .expect("the extreme is one of the values");
        DayValue {
            date: date.format("%Y-%m-%d").to_string(),
            value,
        }
    };
    HourStats {
        hour,
        days: count,
        min: first,
        max: last,
        mean: total / count as f64,
        median,
        min_day: day(first),
        max_day: day(last),
    }
}

/// Summarise `bars` per session hour over `[from, to)` local dates.
pub fn summarize(
    bars: &[Bar],
    session: &Session,
    from: NaiveDate,
    to: NaiveDate,
    weekday: Option<Weekday>,
    tz: Tz,
) -> Summary {
    // One pass: fold every M1 bar into its (day, elapsed hour) bucket.
    let mut buckets: std::collections::BTreeMap<(NaiveDate, u32), (f64, f64)> =
        std::collections::BTreeMap::new();
    for bar in bars {
        let Some(hour) = session.hour_of(bar.time) else {
            continue;
        };
        let Some(date) = local_date(bar.time, tz) else {
            continue;
        };
        buckets
            .entry((date, hour))
            .and_modify(|(low, high)| {
                *low = low.min(bar.low);
                *high = high.max(bar.high);
            })
            .or_insert((bar.low, bar.high));
    }

    let mut by_hour: std::collections::BTreeMap<u32, Vec<(NaiveDate, f64)>> =
        std::collections::BTreeMap::new();
    let mut skipped = 0;
    let mut date = from;
    while date < to {
        if weekday.is_none_or(|wanted| date.weekday() == wanted) {
            let (start, end) = session.window(date);
            let hours = ((end - start + 3_599) / 3_600).max(0) as u32;
            for hour in 0..hours {
                match buckets.get(&(date, hour)) {
                    Some((low, high)) => by_hour.entry(hour).or_default().push((date, high - low)),
                    None => skipped += 1,
                }
            }
        }
        date = match date.succ_opt() {
            Some(next) => next,
            None => break,
        };
    }

    Summary {
        hours: by_hour
            .into_iter()
            .map(|(hour, values)| stats(hour, values))
            .collect(),
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_even_bucket_takes_the_mean_of_the_middle_two() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 7).unwrap();
        let row = stats(2, vec![(date, 4.0), (date, 2.0), (date, 1.0), (date, 3.0)]);
        assert_eq!(row.days, 4);
        assert_eq!(row.min, 1.0);
        assert_eq!(row.max, 4.0);
        assert_eq!(row.mean, 2.5);
        assert_eq!(row.median, 2.5);
        assert_eq!(row.min_day.date, "2026-01-07");
        assert_eq!(row.min_day.value, 1.0);
    }
}

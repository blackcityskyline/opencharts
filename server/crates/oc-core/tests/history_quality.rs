//! 65.9 — quality report on hand-made series: gap, jump, weekend handling
//! and a perfect overlap copy.

use chrono::NaiveDate;
use oc_core::history::ReadBar;
use oc_core::history_quality::{quality_report, QualityOptions};

fn bar(time: i64, close: f64) -> ReadBar {
    ReadBar {
        time,
        open: close,
        high: close + 0.0001,
        low: close - 0.0001,
        close,
        volume: 1.0,
    }
}

#[test]
fn a_gap_and_a_price_jump_are_reported() {
    let start = 1_704_067_200; // 2024-01-01T00:00:00Z, a Monday
    let mut bars: Vec<ReadBar> = (0..20).map(|index| bar(start + index * 60, 1.10)).collect();
    // Skip 20 minutes, then jump by 0.05: both are defects.
    for index in 0..20 {
        bars.push(bar(start + (40 + index) * 60, 1.15));
    }
    let report = quality_report("EURUSD", &bars, None, &[], &QualityOptions::default());
    assert_eq!(report.symbol, "EURUSD");
    assert_eq!(report.gaps.len(), 1, "{:?}", report.gaps);
    assert_eq!(report.gaps[0].from, start + 20 * 60);
    assert_eq!(report.gaps[0].to, start + 40 * 60);
    assert_eq!(report.gaps[0].seconds, 19 * 60);
    assert!(!report.jumps.is_empty(), "the 0.05 jump must be reported");
    assert_eq!(report.jumps[0].time, start + 40 * 60);
    assert!(report.jumps[0].multiple > 5.0);
    let day = report.coverage.first().expect("day coverage");
    assert_eq!(day.bars, 40);
    assert_eq!(day.expected, 1440);
    assert!(!day.weekend);
}

#[test]
fn weekend_days_have_zero_expectation_and_do_not_make_a_gap() {
    // Friday 2024-01-05 23:59 UTC -> Sunday 2024-01-07 22:00 UTC.
    let friday = NaiveDate::from_ymd_opt(2024, 1, 5)
        .expect("date")
        .and_hms_opt(23, 59, 0)
        .expect("time")
        .and_utc()
        .timestamp();
    let sunday = NaiveDate::from_ymd_opt(2024, 1, 7)
        .expect("date")
        .and_hms_opt(22, 0, 0)
        .expect("time")
        .and_utc()
        .timestamp();
    let bars = vec![bar(friday, 1.10), bar(sunday, 1.10)];
    let report = quality_report("EURUSD", &bars, None, &[], &QualityOptions::default());
    assert!(report.gaps.is_empty(), "the weekend is not a data gap");
    let saturday = report
        .coverage
        .iter()
        .find(|day| day.date == "2024-01-06")
        .expect("Saturday coverage");
    assert!(saturday.weekend);
    assert_eq!(saturday.expected, 0);
}

#[test]
fn a_perfect_copy_of_the_source_shows_zero_difference() {
    let start = 1_704_067_200;
    let bars: Vec<ReadBar> = (0..60)
        .map(|index| {
            let close = 1.10 + ((index % 11) as f64 - 5.0) * 0.0001;
            bar(start + index * 60, close)
        })
        .collect();
    let report = quality_report(
        "EURUSD",
        &bars,
        Some(&bars),
        &[],
        &QualityOptions::default(),
    );
    let overlap = report.overlap.expect("overlap comparison");
    assert_eq!(overlap.samples, 60);
    assert_eq!(overlap.median_difference, 0.0);
    assert_eq!(overlap.p95_difference, 0.0);
    let correlation = overlap.return_correlation.expect("correlation");
    assert!((correlation - 1.0).abs() < 1e-12, "{correlation}");
}

//! 65.7 — synthetic overlapping series for the seam, offset measurement,
//! optional adjustment, short-overlap/large-offset warnings and DST.

use chrono::NaiveDate;
use oc_core::history::{compose_history, fold_m1, ReadBar, SeamOptions};

fn bar(time: i64, close: f64) -> ReadBar {
    ReadBar {
        time,
        open: close - 0.0001,
        high: close + 0.0002,
        low: close - 0.0002,
        close,
        volume: 1.0,
    }
}

fn live_close(time: i64) -> f64 {
    1.10 + ((time.div_euclid(3600).rem_euclid(7) as f64) - 3.0) * 0.0001
}

#[test]
fn seam_offset_is_measured_and_adjustment_is_off_by_default() {
    let seam = 1_700_000_040;
    let start = seam - 86_400;
    let end = seam + 2 * 86_400;
    let offset = 0.0005;
    let history: Vec<ReadBar> = (start..end)
        .step_by(3600)
        .map(|time| bar(time, live_close(time) + offset))
        .collect();
    let live: Vec<ReadBar> = (seam..end)
        .step_by(3600)
        .map(|time| bar(time, live_close(time)))
        .collect();
    let options = SeamOptions::default();

    let composed = compose_history(&history, &live, seam, false, &options);
    assert_eq!(composed.measurement.seam_time, seam);
    assert_eq!(composed.measurement.samples, 48);
    assert!((composed.measurement.median_offset - offset).abs() < 1e-9);
    assert!((composed.measurement.p95_offset - offset).abs() < 1e-9);
    assert!(!composed.measurement.adjusted);
    assert!(composed.measurement.warning.is_none());
    assert!(composed.measurement.overlap_seconds >= 86_400);
    assert!(composed
        .bars
        .iter()
        .take_while(|bar| bar.time < seam)
        .all(|bar| bar.close > live_close(bar.time) + 0.0004));
    assert_eq!(
        composed
            .bars
            .iter()
            .find(|bar| bar.time == seam)
            .expect("seam bar")
            .close,
        live_close(seam)
    );

    let adjusted = compose_history(&history, &live, seam, true, &options);
    assert!(adjusted.measurement.adjusted);
    let older = adjusted
        .bars
        .iter()
        .find(|bar| bar.time == start)
        .expect("old bar");
    assert!((older.close - (live_close(start) + offset - offset)).abs() < 1e-9);
    let seam_bar = adjusted
        .bars
        .iter()
        .find(|bar| bar.time == seam)
        .expect("seam bar");
    assert_eq!(seam_bar.close, live_close(seam));
}

#[test]
fn short_overlap_and_large_offset_warn_and_do_not_adjust() {
    let seam = 1_700_000_040;
    let options = SeamOptions::default();
    let history_short: Vec<ReadBar> = (seam..seam + 2 * 3600)
        .step_by(3600)
        .map(|time| bar(time, live_close(time) + 0.0005))
        .collect();
    let live_short: Vec<ReadBar> = (seam..seam + 2 * 3600)
        .step_by(3600)
        .map(|time| bar(time, live_close(time)))
        .collect();
    let short = compose_history(&history_short, &live_short, seam, true, &options);
    let warning = short.measurement.warning.expect("short overlap warning");
    assert!(
        warning.contains("day") || warning.contains("overlap"),
        "{warning}"
    );
    assert!(!short.measurement.adjusted);

    let end = seam + 2 * 86_400;
    let history_far: Vec<ReadBar> = (seam..end)
        .step_by(3600)
        .map(|time| bar(time, live_close(time) + 0.05))
        .collect();
    let live_long: Vec<ReadBar> = (seam..end)
        .step_by(3600)
        .map(|time| bar(time, live_close(time)))
        .collect();
    let far = compose_history(&history_far, &live_long, seam, true, &options);
    let warning = far.measurement.warning.expect("offset tolerance warning");
    assert!(
        warning.contains("tolerance") || warning.contains("offset"),
        "{warning}"
    );
    assert!(!far.measurement.adjusted);
}

#[test]
fn dst_does_not_move_the_seam_or_utc_buckets() {
    // 2024-03-10 07:00 UTC is the US spring DST transition in New York.
    let seam = NaiveDate::from_ymd_opt(2024, 3, 10)
        .expect("date")
        .and_hms_opt(7, 0, 0)
        .expect("time")
        .and_utc()
        .timestamp();
    let start = seam - 2 * 86_400;
    let end = seam + 2 * 86_400;
    let offset = 0.0002;
    let history: Vec<ReadBar> = (start..end)
        .step_by(60)
        .map(|time| bar(time, live_close(time) + offset))
        .collect();
    let live: Vec<ReadBar> = (seam..end)
        .step_by(60)
        .map(|time| bar(time, live_close(time)))
        .collect();
    let composed = compose_history(&history, &live, seam, false, &SeamOptions::default());
    assert_eq!(composed.measurement.seam_time, seam);
    assert!((composed.measurement.median_offset - offset).abs() < 1e-9);
    assert_eq!(
        composed
            .bars
            .iter()
            .find(|bar| bar.time == seam)
            .expect("seam bar")
            .time,
        seam
    );
    let folded = fold_m1(composed.bars, 3600);
    assert!(folded.iter().all(|bar| bar.time % 3600 == 0));
    assert!(folded.iter().any(|bar| bar.time == seam));
    assert!(folded
        .windows(2)
        .all(|pair| pair[1].time - pair[0].time == 3600));
}

#[test]
fn an_absolute_tail_of_offsets_warns_even_when_the_signed_median_is_zero() {
    let seam = 1_700_000_040;
    let history: Vec<ReadBar> = (0..48)
        .map(|index| {
            let time = seam + index * 3600;
            let offset = if index >= 29 { -0.05 } else { 0.0 };
            bar(time, live_close(time) + offset)
        })
        .collect();
    let live: Vec<ReadBar> = (0..48)
        .map(|index| {
            let time = seam + index * 3600;
            bar(time, live_close(time))
        })
        .collect();
    let composed = compose_history(&history, &live, seam, true, &SeamOptions::default());
    let warning = composed
        .measurement
        .warning
        .expect("a 40% negative tail above tolerance must warn");
    assert!(
        warning.contains("tolerance") || warning.contains("offset"),
        "{warning}"
    );
    assert!(!composed.measurement.adjusted);
}

#[test]
fn a_sparse_overlap_with_too_few_samples_warns() {
    let seam = 1_700_000_040;
    let history = vec![
        bar(seam, live_close(seam) + 0.0005),
        bar(seam + 2 * 86_400, live_close(seam + 2 * 86_400) + 0.0005),
    ];
    let live = vec![
        bar(seam, live_close(seam)),
        bar(seam + 2 * 86_400, live_close(seam + 2 * 86_400)),
    ];
    let composed = compose_history(&history, &live, seam, true, &SeamOptions::default());
    let warning = composed
        .measurement
        .warning
        .expect("two sparse samples must warn");
    assert!(
        warning.contains("sample") || warning.contains("overlap"),
        "{warning}"
    );
    assert!(!composed.measurement.adjusted);
}

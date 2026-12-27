//! 65.3 — the history importer framework against a fixture source and a fake
//! source: resume by day, no-op repeat, no-op dry run, per-source rate limit
//! and no secrets in the import log.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

use chrono::NaiveDate;
use ocd::{
    history::{Bar, HistoryStore},
    history_import::{import, DayDownload, DayPlan, HistorySource, ImportOptions, SourceFuture},
};
use serde_json::{json, Value};
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-cli-history-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn cli(args: &[String]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ocd-cli"))
        .args(args)
        .output()
        .expect("run ocd-cli");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A fixture day: 2024-01-01 is 1704067200; two M1 bars keep the arithmetic
/// obvious and the fixture bytes small.
fn fixture_day(root: &Path, symbol: &str, date: &str, day_start: i64) -> u64 {
    let dir = root.join(symbol);
    fs::create_dir_all(&dir).expect("fixture symbol dir");
    let bars = vec![
        json!({"ts": day_start + 60, "o": 1.10, "h": 1.12, "l": 1.09, "c": 1.11, "v": 10.0, "n_ticks": 5}),
        json!({"ts": day_start + 120, "o": 1.11, "h": 1.13, "l": 1.10, "c": 1.12, "v": 11.0, "n_ticks": 6}),
    ];
    let bytes = serde_json::to_vec(&bars).expect("fixture json");
    let path = dir.join(format!("{date}.json"));
    fs::write(&path, &bytes).expect("write fixture");
    bytes.len() as u64
}

fn args(history: &Path, fixture: &Path, from: &str, to: &str, dry_run: bool) -> Vec<String> {
    let mut args = vec![
        "history".to_owned(),
        "import".to_owned(),
        "--source".to_owned(),
        "fixture".to_owned(),
        "--symbol".to_owned(),
        "EURUSD".to_owned(),
        "--from".to_owned(),
        from.to_owned(),
        "--to".to_owned(),
        to.to_owned(),
        "--history-dir".to_owned(),
        history.display().to_string(),
        "--fixture-dir".to_owned(),
        fixture.display().to_string(),
    ];
    if dry_run {
        args.push("--dry-run".to_owned());
    }
    args
}

fn meta_count(path: &Path) -> i64 {
    ocd_cli::block_on(async {
        let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
            .await
            .expect("open history");
        let count = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
            .fetch_one(&pool)
            .await
            .expect("meta count");
        pool.close().await;
        count
    })
}

fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).expect("read dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .expect("relative")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((relative, fs::read(&path).expect("read snapshot file")));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn log_entries(history: &Path) -> Vec<Value> {
    fs::read_to_string(history.join("import.log"))
        .expect("import log")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("log json"))
        .collect()
}

#[test]
fn resume_after_a_break_skips_imported_days_and_completes_the_range() {
    let root = temp("resume");
    let fixture = root.join("fixture");
    let history = root.join("history");
    fixture_day(&fixture, "EURUSD", "2024-01-01", 1_704_067_200);
    fixture_day(&fixture, "EURUSD", "2024-01-03", 1_704_067_200 + 2 * 86_400);

    let first = cli(&args(&history, &fixture, "2024-01-01", "2024-01-03", false));
    assert!(!first.0, "the missing middle day stops the run");
    assert!(first.1.contains("2024-01-01"), "{}", first.1);
    assert!(
        first.2.contains("2024-01-02") || first.2.contains("fixture"),
        "{}",
        first.2
    );
    let file = HistoryStore::new(&history).file_path("EURUSD", 2024);
    assert_eq!(
        meta_count(&file),
        1,
        "only day 1 was committed before the break"
    );
    let paused = snapshot(&history);
    assert!(
        paused.iter().any(|(name, _)| name == "import.log"),
        "the first imported day is logged"
    );

    fixture_day(&fixture, "EURUSD", "2024-01-02", 1_704_067_200 + 86_400);
    let second = cli(&args(&history, &fixture, "2024-01-01", "2024-01-03", false));
    assert!(second.0, "{}\n{}", second.1, second.2);
    assert!(second.1.contains("skipped 1"), "{}", second.1);
    assert!(second.1.contains("imported 2 day(s)"), "{}", second.1);
    assert_eq!(meta_count(&file), 3, "day 1 was not imported twice");

    let entries = log_entries(&history);
    let mut days: Vec<String> = entries
        .iter()
        .filter(|entry| entry["entry"] == "day")
        .map(|entry| entry["day"].as_str().expect("day").to_owned())
        .collect();
    days.sort();
    assert_eq!(days, vec!["2024-01-01", "2024-01-02", "2024-01-03"]);
    for entry in &entries {
        assert_eq!(entry["datasetHash"].as_str().map(str::len), Some(64));
    }
    assert!(
        entries
            .iter()
            .any(|entry| entry["entry"] == "run" && entry["days"] == 3),
        "the completed resume logs a run summary: {entries:?}"
    );
}

#[test]
fn a_repeated_run_changes_nothing() {
    let root = temp("repeat");
    let fixture = root.join("fixture");
    let history = root.join("history");
    fixture_day(&fixture, "EURUSD", "2024-01-01", 1_704_067_200);
    fixture_day(&fixture, "EURUSD", "2024-01-02", 1_704_067_200 + 86_400);
    let command = args(&history, &fixture, "2024-01-01", "2024-01-02", false);
    let first = cli(&command);
    assert!(first.0, "{}\n{}", first.1, first.2);
    let before = snapshot(&history);

    let second = cli(&command);
    assert!(second.0, "{}\n{}", second.1, second.2);
    assert!(second.1.contains("imported 0 day(s)"), "{}", second.1);
    assert!(second.1.contains("skipped 2"), "{}", second.1);
    let after = snapshot(&history);
    assert_eq!(
        after, before,
        "a repeated run rewrote the store, manifest or log"
    );
}

#[test]
fn a_dry_run_lists_days_and_sizes_and_touches_nothing() {
    let root = temp("dry");
    let fixture = root.join("fixture");
    let history = root.join("history");
    fixture_day(&fixture, "EURUSD", "2024-01-01", 1_704_067_200);
    fixture_day(&fixture, "EURUSD", "2024-01-02", 1_704_067_200 + 86_400);
    // Invalid data still lists a size: the dry run plans, it does not fetch.
    fs::write(
        fixture.join("EURUSD/2024-01-02.json"),
        b"not fetched in a dry run",
    )
    .expect("overwrite fixture");
    let expected_size = fs::metadata(fixture.join("EURUSD/2024-01-02.json"))
        .expect("size")
        .len();

    let result = cli(&args(&history, &fixture, "2024-01-01", "2024-01-02", true));
    assert!(result.0, "{}\n{}", result.1, result.2);
    assert!(!history.exists(), "a dry run created the history directory");
    assert!(result.1.contains("2024-01-01"), "{}", result.1);
    assert!(result.1.contains("2024-01-02"), "{}", result.1);
    assert!(
        result.1.contains(&format!("{expected_size} bytes")),
        "the planned size is printed: {}",
        result.1
    );
    assert!(result.1.contains("dry run: 2 day(s)"), "{}", result.1);
}

#[test]
fn a_restart_repairs_a_manifest_left_stale_after_a_committed_batch() {
    let root = temp("crash-manifest");
    let fixture = root.join("fixture");
    let history = root.join("history");
    let ts = 1_704_067_200;
    fixture_day(&fixture, "EURUSD", "2024-01-01", ts);
    fixture_day(&fixture, "EURUSD", "2024-01-02", ts + 86_400);
    let day1 = cli(&args(&history, &fixture, "2024-01-01", "2024-01-01", false));
    assert!(day1.0, "{}\n{}", day1.1, day1.2);
    let stale = fs::read(history.join("manifest.json")).expect("manifest after day 1");
    let day2 = cli(&args(&history, &fixture, "2024-01-02", "2024-01-02", false));
    assert!(day2.0, "{}\n{}", day2.1, day2.2);
    // Put back the day-1 manifest: the SQLite file already has both days.
    fs::write(history.join("manifest.json"), &stale).expect("stale manifest");
    let file = HistoryStore::new(&history).file_path("EURUSD", 2024);
    let data_before = fs::read(&file).expect("history file");

    let rerun = cli(&args(&history, &fixture, "2024-01-01", "2024-01-02", false));
    assert!(rerun.0, "{}\n{}", rerun.1, rerun.2);
    assert!(rerun.1.contains("imported 0 day(s)"), "{}", rerun.1);
    let manifest: ocd::history::Manifest =
        serde_json::from_slice(&fs::read(history.join("manifest.json")).expect("manifest"))
            .expect("manifest json");
    let entry = manifest
        .files
        .iter()
        .find(|entry| entry.symbol == "EURUSD" && entry.year == 2024)
        .expect("EURUSD entry");
    assert_eq!(
        entry.coverage.bars, 4,
        "the restart rebuilt the manifest from both committed days"
    );
    assert_eq!(
        fs::read(&file).expect("history file"),
        data_before,
        "reconciliation did not rewrite the data file"
    );
}

struct FakeSource {
    interval: Duration,
    secret: &'static str,
    calls: Mutex<Vec<Instant>>,
}

impl HistorySource for FakeSource {
    fn kind(&self) -> &str {
        "fake"
    }

    fn venue(&self) -> &str {
        "test-venue"
    }

    fn price_side(&self) -> &str {
        "mid"
    }

    fn request_interval(&self) -> Duration {
        self.interval
    }

    fn plan_day(&self, _symbol: &str, day: NaiveDate) -> Result<DayPlan, String> {
        Ok(DayPlan {
            day,
            description: format!("fixture {day}"),
            bytes: 100,
        })
    }

    fn fetch_day<'a>(&'a self, _symbol: &'a str, day: NaiveDate) -> SourceFuture<'a, DayDownload> {
        Box::pin(async move {
            self.calls.lock().expect("calls").push(Instant::now());
            let ts = day
                .and_hms_opt(0, 1, 0)
                .expect("midnight")
                .and_utc()
                .timestamp();
            Ok(DayDownload {
                bars: vec![Bar {
                    ts,
                    o: 1.10,
                    h: 1.12,
                    l: 1.09,
                    c: 1.11,
                    v: 10.0,
                    n_ticks: 5,
                }],
                bytes: 100,
            })
        })
    }
}

#[test]
fn import_is_rate_limited_per_source_and_never_logs_its_secret() {
    let root = temp("rate");
    let history = root.join("history");
    let source = FakeSource {
        interval: Duration::from_millis(60),
        secret: "super-secret-api-key-123",
        calls: Mutex::new(Vec::new()),
    };
    let summary = ocd_cli::block_on(import(
        &HistoryStore::new(&history),
        &source,
        &ImportOptions {
            symbol: "EURUSD".to_owned(),
            from: NaiveDate::from_ymd_opt(2024, 1, 1).expect("date"),
            to: NaiveDate::from_ymd_opt(2024, 1, 2).expect("date"),
            dry_run: false,
        },
    ))
    .expect("import");
    assert_eq!(summary.days_imported, 2);
    assert_eq!(summary.bars, 2);
    let calls = source.calls.lock().expect("calls");
    assert_eq!(calls.len(), 2);
    let gap = calls[1].duration_since(calls[0]);
    assert!(
        gap >= Duration::from_millis(55),
        "requests were not spaced by the source interval: {gap:?}"
    );
    drop(calls);

    for (name, bytes) in snapshot(&history) {
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(source.secret),
            "the secret leaked into {name}"
        );
    }
}

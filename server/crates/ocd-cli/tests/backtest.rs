//! 56.11: the laptop's `backtest run` is the box's engine, so the same job
//! must reach the same result hash on both.

use std::{fs, path::Path};

use ocd::backtest::{Service, DEFAULT_MEMORY_CAP};
use serde_json::{json, Value};

fn steps(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|i| {
                json!({
                    "time": 1_700_000_040i64 + (i as i64) * 60,
                    "open": 1.1, "high": 1.101, "low": 1.099,
                    "close": 1.1, "volume": 1
                })
            })
            .collect(),
    )
}

fn job() -> Value {
    json!({
        "source": r#"strategy({ id: "t", name: "t",
            onStep(c) { if (!c.state.done) { c.state.done = true;
                c.order({ side: "long", type: "market", size: 0.1 }); } } });"#,
        "config": {
            "symbol": "EURUSD",
            "stepSeconds": 60,
            "anchor": "calendar_day",
            "steps": steps(6),
            "spec": {
                "tickSize": 0.0001, "tickValue": 10, "lotStep": 0.01,
                "minLot": 0.01, "maxLot": 100, "contractSize": 100000,
                "base": "EUR", "quote": "USD", "accountCurrency": "USD"
            },
            "account": {
                "status": "active", "equity": 10000, "balance": 10000,
                "marginUsed": 0, "positions": [], "orders": [], "dayResult": 0
            },
            "seed": 1
        }
    })
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch");
    dir
}

#[test]
fn the_laptop_and_the_box_produce_the_same_result_hash() {
    let dir = scratch("backtest");
    let document = job();

    // The box: the queue runs the job, the recorder hashes the report.
    let service = Service::new(DEFAULT_MEMORY_CAP);
    let request: ocd::backtest::JobRequest = serde_json::from_value(document.clone()).expect("job");
    let id = service.submit(request.clone(), None).expect("submit");
    service.run_pending();
    let report = service
        .get(&id, None)
        .expect("job")
        .report
        .expect("a finished run has a report");
    let expected = ocd::experiments::result_hash(&request.source, &request.config, &report);

    // The laptop: the same document through the CLI binary.
    let job_path = dir.join("job.json");
    fs::write(&job_path, serde_json::to_vec(&document).expect("json")).expect("write");
    let lab = dir.join("lab");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd-cli"))
        .args(["backtest", "run", path(&job_path), "--lab", path(&lab)])
        .output()
        .expect("run the CLI");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answer: Value = serde_json::from_slice(&output.stdout).expect("json answer");
    assert_eq!(
        answer["resultHash"],
        json!(expected),
        "the laptop is the box's engine"
    );
    let id = answer["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the run was recorded: {answer}"));
    assert!(lab.join(".git").exists(), "the record is a git repository");
    // The local repository holds what the box's would: the record, its hash,
    // and one commit that names the run.
    let written: Value = serde_json::from_slice(
        &fs::read(lab.join("runs").join(id).join("run.json")).expect("run.json"),
    )
    .expect("json");
    assert_eq!(
        written["resultHash"],
        json!(expected),
        "the record is the run"
    );
    assert_eq!(written["state"], json!("done"));
    let log = std::process::Command::new("git")
        .args(["-C", path(&lab), "log", "--oneline"])
        .output()
        .expect("git log");
    let log = String::from_utf8_lossy(&log.stdout);
    assert!(
        log.lines().any(|line| line.contains(&format!("run: {id}"))),
        "one commit per run: {log}"
    );
    let _ = fs::remove_dir_all(&dir);
}

fn path(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

#[test]
fn lab_is_refused_outside_a_backtest_run() {
    // 56.13: `--lab` used to be accepted by every command and ignored by all
    // but one, which reads as if the local repository had been used.
    let dir = scratch("lab-flag");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ocd-cli"))
        .args(["run", "--cmd", "health", "--lab", path(&dir)])
        .output()
        .expect("run the CLI");
    assert!(!output.status.success(), "--lab is not a `run` option");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("`backtest run`"),
        "the refusal names where --lab belongs: {stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

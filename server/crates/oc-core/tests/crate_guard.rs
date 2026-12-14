//! The crate guard (docs/ROADMAP.md → 67.1).
//!
//! `oc-core` is the pure execution model: no runtime, no database, no network,
//! no clock of its own. This test reads `ALLOWED_DEPS`, `cargo metadata` and
//! the source tree, and fails on anything outside that contract. The two
//! fixtures under `tests/fixtures/` prove it actually fails: a guard that only
//! ever passes is a comment.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Names a dependency must not have, whether or not `ALLOWED_DEPS` lists them.
const FORBIDDEN_CRATES: &[&str] = &["tokio", "sqlx", "axum", "reqwest", "rusqlite"];

/// The only file allowed to read the wall clock, and only through its trait.
const CLOCK_FILE: &str = "src/clock.rs";

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn allowed() -> Vec<String> {
    let text =
        fs::read_to_string(crate_dir().join("ALLOWED_DEPS")).expect("ALLOWED_DEPS is missing");
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Normal dependencies of the package at `dir`, from `cargo metadata`.
fn normal_deps(dir: &Path) -> Vec<String> {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(dir.join("Cargo.toml"))
        .output()
        .expect("cargo metadata did not run");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("cargo metadata is not JSON");
    let packages = metadata["packages"].as_array().expect("no packages");
    let package = packages.first().expect("no package in the manifest");
    package["dependencies"]
        .as_array()
        .map(|deps| {
            deps.iter()
                .filter(|dep| dep["kind"].is_null())
                .filter_map(|dep| dep["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            into.push(path);
        }
    }
}

/// Every reason the crate at `dir` breaks the contract, one per line.
fn violations(dir: &Path) -> Vec<String> {
    let permitted = allowed();
    let mut problems = Vec::new();

    for dep in normal_deps(dir) {
        if FORBIDDEN_CRATES.contains(&dep.as_str()) {
            problems.push(format!("forbidden dependency `{dep}`"));
        } else if !permitted.contains(&dep) && dir == crate_dir() {
            problems.push(format!("`{dep}` is not in ALLOWED_DEPS"));
        }
    }

    let mut files = Vec::new();
    rust_files(&dir.join("src"), &mut files);
    for file in files {
        let relative = file
            .strip_prefix(dir)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let text = fs::read_to_string(&file).unwrap_or_default();
        for (index, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for token in FORBIDDEN_CRATES {
                if code.contains(token) {
                    problems.push(format!("{relative}:{}: `{token}`", index + 1));
                }
            }
            let clock = code.contains("SystemTime::now") || code.contains("Instant::now");
            if clock && relative != CLOCK_FILE {
                problems.push(format!(
                    "{relative}:{}: reads the clock outside {CLOCK_FILE}",
                    index + 1
                ));
            }
        }
    }

    problems
}

#[test]
fn the_current_crate_keeps_its_contract() {
    let problems = violations(&crate_dir());
    assert!(
        problems.is_empty(),
        "oc-core broke its guard:\n{}",
        problems.join("\n")
    );
    // The allowlist must describe this crate, not a wish: every listed crate
    // is used, so a stale line is caught here rather than by nobody.
    let deps = normal_deps(&crate_dir());
    for name in allowed() {
        assert!(
            deps.contains(&name),
            "ALLOWED_DEPS lists unused crate `{name}`"
        );
    }
}

#[test]
fn the_guard_fails_on_a_forbidden_dependency() {
    let fixture = crate_dir().join("tests/fixtures/bad-deps");
    let problems = violations(&fixture);
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("forbidden dependency `tokio`")),
        "the fixture's tokio dependency was not refused: {problems:?}"
    );
}

#[test]
fn the_guard_fails_on_a_clock_call() {
    let fixture = crate_dir().join("tests/fixtures/clock");
    let problems = violations(&fixture);
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("reads the clock")),
        "the fixture's clock call was not refused: {problems:?}"
    );
}

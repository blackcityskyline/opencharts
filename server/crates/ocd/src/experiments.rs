//! Reproducible experiment records (docs/ROADMAP.md → 56.8).
//!
//! A finished run writes `runs/<id>/run.json`, `trades.json` and a small
//! `summary.json` (the list's view) into a git repository under `OCD_LAB_DIR`
//! (`/data/lab`), and every write is a commit: the strategy source, its parameters and the result hash of each run
//! are in history, so "re-run" either reproduces the numbers or the history
//! shows what changed. The `git` binary does the versioning; there is no new
//! crate and no second store.
//!
//! Strategies live in `strategies/<name>.js`. A save writes the file and
//! commits only when the bytes changed, so an editor that saves without editing
//! does not fill the log.
//!
//! The record holds the submitted config verbatim, including its `steps`: that
//! is what makes a re-run reproduce the same numbers without asking the archive
//! for a range again. It is also the record's size ceiling — a year of M1 is a
//! 35 MB run.json, so the repo grows by the data of every run.
//! `ponytail:` embed the steps; switch to archive references when runs get big.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::backtest::JobRequest;

pub const STRATEGIES: &str = "strategies";
pub const RUNS: &str = "runs";

/// `OCD_LAB_DIR`, or `/data/lab` like every other data path here.
pub fn root_from_env() -> PathBuf {
    std::env::var("OCD_LAB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/data/lab"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The identity of a run: the same source, config and report always hash the
/// same, which is what a re-run is compared against.
pub fn result_hash(source: &str, config: &Value, report: &Value) -> String {
    sha256_hex(
        &serde_json::to_vec(&json!({
            "source": source,
            "config": config,
            "report": report,
        }))
        .expect("a strategy config is JSON"),
    )
}

/// A strategy file name: lowercase, digits and dashes, no separators, so the
/// path is one that `strategies/<name>.js` can always name.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
}

/// One write at a time: the HTTP strategy save runs on a tokio worker and the
/// worker's run record on a blocking thread, and two `git add`/`commit` pairs
/// in one repository race on `index.lock`.
static LAB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Store { root: root.into() }
    }

    pub fn from_env() -> Self {
        Store::new(root_from_env())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["-c", "user.name=ocd", "-c", "user.email=ocd@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .map_err(|error| format!("git is not runnable: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Creates the repository on the first write. The initial empty commit is
    /// what makes the first strategy save a diff instead of the root commit.
    pub fn ensure(&self) -> Result<(), String> {
        fs::create_dir_all(self.root.join(STRATEGIES)).map_err(|error| error.to_string())?;
        fs::create_dir_all(self.root.join(RUNS)).map_err(|error| error.to_string())?;
        // `.git` is a file in a worktree; only a missing one needs init.
        if !self.root.join(".git").exists() {
            self.git(&["init", "-q"])?;
        }
        if self.git(&["rev-parse", "--verify", "HEAD"]).is_err() {
            self.git(&["commit", "--allow-empty", "-q", "-m", "lab: start"])?;
        }
        Ok(())
    }

    /// Writes a strategy and commits the edit; returns the commit the file is
    /// at. Saving identical bytes leaves the log alone.
    pub fn save_strategy(&self, name: &str, source: &str) -> Result<String, String> {
        if !valid_name(name) {
            return Err(format!(
                "`{name}` is not a strategy name (lowercase, digits, dashes)"
            ));
        }
        let _write = LAB_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        self.ensure()?;
        let path = format!("{STRATEGIES}/{name}.js");
        let full = self.root.join(&path);
        if fs::read_to_string(&full).ok().as_deref() != Some(source) {
            fs::write(&full, source).map_err(|error| error.to_string())?;
            self.commit(&[&path], &format!("strategy: {name}"))?;
        }
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn strategy(&self, name: &str) -> Option<String> {
        if !valid_name(name) {
            return None;
        }
        fs::read_to_string(self.root.join(STRATEGIES).join(format!("{name}.js"))).ok()
    }

    /// Writes a finished run and commits it; returns the run id.
    pub fn record(&self, request: &JobRequest, report: &Value) -> Result<String, String> {
        let _write = LAB_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        self.ensure()?;
        let source_hash = sha256_hex(request.source.as_bytes());
        let id = self.next_id();
        let dir = self.root.join(RUNS).join(&id);
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;

        let steps = request.config["steps"].as_array().map(Vec::len);
        let config = &request.config;
        let summary = json!({
            "ok": report["ok"],
            "cancelled": report["cancelled"],
            "error": report["error"],
            "fills": report["fills"].as_array().map(Vec::len).unwrap_or(0),
            "orders": report["orders"].as_array().map(Vec::len).unwrap_or(0),
            "trades": report["trades"].as_array().map(Vec::len).unwrap_or(0),
            "refusals": report["refusals"].clone(),
            "balance": report["account"]["balance"],
            "equity": report["account"]["equity"],
        });
        let record = json!({
            "id": id,
            "createdAt": crate::now_seconds(),
            "state": if report["ok"].as_bool() == Some(true) { "done" } else { "failed" },
            "strategy": {
                "name": config["strategy"].as_str(),
                "hash": source_hash,
                "source": request.source,
            },
            "parameters": config["inputs"].clone(),
            "symbol": config["symbol"],
            "stepSeconds": config["stepSeconds"],
            "costs": config["costs"],
            "seed": config["seed"],
            "ocdVersion": env!("CARGO_PKG_VERSION"),
            "dataRange": {
                "steps": steps,
                "from": config["steps"].get(0).and_then(|step| step["time"].as_i64()),
                "to": config["steps"].as_array().and_then(|steps| steps.last()).and_then(|step| step["time"].as_i64()),
            },
            "config": config,
            "resultHash": result_hash(&request.source, config, report),
            "summary": summary,
        });
        let brief = json!({
            "id": record["id"],
            "createdAt": record["createdAt"],
            "state": record["state"],
            "strategy": { "name": record["strategy"]["name"], "hash": record["strategy"]["hash"] },
            "symbol": record["symbol"],
            "resultHash": record["resultHash"],
            "summary": record["summary"],
        });
        fs::write(
            dir.join("run.json"),
            serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        // The list reads this one small file: a year of M1 in `run.json` must
        // not be parsed to draw a table.
        fs::write(
            dir.join("summary.json"),
            serde_json::to_vec_pretty(&brief).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        // The trade list is separate so the summary stays greppable in history.
        let trades = report["trades"].as_array().cloned().unwrap_or_default();
        fs::write(
            dir.join("trades.json"),
            serde_json::to_vec_pretty(&trades).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        self.commit(
            &[
                &format!("{RUNS}/{id}/run.json"),
                &format!("{RUNS}/{id}/summary.json"),
                &format!("{RUNS}/{id}/trades.json"),
            ],
            &format!("run: {id} {}", &source_hash[..8]),
        )?;
        Ok(id)
    }

    /// The listed view: newest first, from `summary.json` only.
    pub fn list(&self) -> Vec<Value> {
        let mut runs: Vec<Value> = fs::read_dir(self.root.join(RUNS))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| fs::read_to_string(entry.path().join("summary.json")).ok())
                    .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
                    .collect()
            })
            .unwrap_or_default();
        runs.sort_by(|left, right| right["id"].as_str().cmp(&left["id"].as_str()));
        runs
    }

    /// One run with its trade list. A missing `trades.json` is an empty list,
    /// not a missing run: the record exists and can still be re-run.
    pub fn get(&self, id: &str) -> Option<Value> {
        if !valid_run_id(id) {
            return None;
        }
        let dir = self.root.join(RUNS).join(id);
        let mut run: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("run.json")).ok()?).ok()?;
        run["trades"] = fs::read_to_string(dir.join("trades.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Some(run)
    }

    /// The job a re-run submits: the recorded source and config, unchanged.
    pub fn rerun(&self, id: &str) -> Result<JobRequest, String> {
        let run = self.get(id).ok_or_else(|| format!("no run `{id}`"))?;
        let source = run["strategy"]["source"]
            .as_str()
            .ok_or_else(|| format!("run `{id}` has no strategy source"))?
            .to_owned();
        let config = run["config"].clone();
        if config["steps"]
            .as_array()
            .map(Vec::is_empty)
            .unwrap_or(true)
        {
            return Err(format!("run `{id}` has no steps to re-run"));
        }
        Ok(JobRequest { source, config })
    }

    fn commit(&self, paths: &[&str], message: &str) -> Result<(), String> {
        let mut add = vec!["add", "--"];
        add.extend_from_slice(paths);
        self.git(&add)?;
        if self.git(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(());
        }
        // Path-scoped: a file someone else staged is not part of this commit.
        let mut commit = vec!["commit", "-q", "-m", message, "--"];
        commit.extend_from_slice(paths);
        self.git(&commit)?;
        Ok(())
    }

    fn next_id(&self) -> String {
        let base = format!("run{}", crate::now_seconds());
        if !self.root.join(RUNS).join(&base).exists() {
            return base;
        }
        for round in 2..10_000 {
            let id = format!("{base}-{round}");
            if !self.root.join(RUNS).join(&id).exists() {
                return id;
            }
        }
        format!("{base}-x{}", std::process::id())
    }
}

/// `GET /api/backtest/runs`: every recorded experiment, newest first.
pub async fn list(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> axum::Json<Value> {
    axum::Json(json!({ "runs": state.lab().list() }))
}

/// `GET /api/backtest/runs/{id}`: the record, its trade list and the config a
/// re-run would submit.
pub async fn get(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    state.lab().get(&id).map(axum::Json).ok_or_else(|| {
        crate::auth::ApiError::new(axum::http::StatusCode::NOT_FOUND, "no_run", "unknown run")
    })
}

/// `POST /api/backtest/runs/{id}/rerun`: queue the recorded job again. The
/// numbers must match the record's `resultHash`; a diff is the run's answer.
pub async fn rerun(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let request = state
        .lab()
        .rerun(&id)
        .map_err(|error| crate::auth::ApiError::new(StatusCode::NOT_FOUND, "no_run", error))?;
    let job = state
        .backtest()
        .submit(request)
        .map_err(|refused| refused.api_error())?;
    Ok(axum::Json(json!({ "id": job })))
}

/// `GET /api/backtest/strategies/{name}`: the file the repository holds.
pub async fn strategy(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    state
        .lab()
        .strategy(&name)
        .map(|source| axum::Json(json!({ "name": name, "source": source })))
        .ok_or_else(|| {
            crate::auth::ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "no_strategy",
                "unknown strategy",
            )
        })
}

/// `PUT /api/backtest/strategies/{name}`: save and commit an edit.
pub async fn save_strategy(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(name): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let source = body["source"].as_str().ok_or_else(|| {
        crate::auth::ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`source` is required",
        )
    })?;
    let commit = state.lab().save_strategy(&name, source).map_err(|error| {
        crate::auth::ApiError::new(StatusCode::BAD_REQUEST, "bad_strategy", error)
    })?;
    Ok(axum::Json(json!({ "name": name, "commit": commit })))
}

/// `POST /api/backtest/runs/{id}/journal`: copy the run's closed trades into the
/// journal with `source=backtest` and the run id. Re-importing is a no-op.
pub async fn journal(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let Some(account) = body["account"].as_str() else {
        return Err(crate::auth::ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`account` is required",
        ));
    };
    let run = state.lab().get(&id).ok_or_else(|| {
        crate::auth::ApiError::new(StatusCode::NOT_FOUND, "no_run", "unknown run")
    })?;
    let written = import(&state.pool, &id, account, &run)
        .await
        .map_err(crate::auth::ApiError::internal)?;
    Ok(axum::Json(json!({ "imported": written })))
}

/// The journal rows behind the route, pure enough to test: one closed trade
/// per closed position slice, at the run's own prices and contract size.
pub async fn import(
    pool: &sqlx::SqlitePool,
    run_id: &str,
    account: &str,
    run: &Value,
) -> Result<usize, String> {
    let tick = run["config"]["spec"]["tickSize"]
        .as_f64()
        .unwrap_or(0.00001);
    if !(tick.is_finite() && tick > 0.0) {
        return Err(format!("run `{run_id}` has no usable tick size"));
    }
    let contract = run["config"]["spec"]["contractSize"]
        .as_f64()
        .unwrap_or(100_000.0);
    let commission_per_lot = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    let tick_text = format!("{tick}");
    let Some(trades) = run["trades"].as_array() else {
        return Ok(0);
    };
    let mut transaction = pool.begin().await.map_err(|error| error.to_string())?;
    let mut written = 0;
    for (index, trade) in trades.iter().enumerate() {
        let Some(side) = trade["side"].as_str() else {
            continue;
        };
        let long = side == "long";
        let lots = trade["lots"].as_f64().unwrap_or(0.0);
        let entry = trade["entry"].as_f64().unwrap_or(0.0);
        let exit = trade["exit"].as_f64().unwrap_or(0.0);
        // A slice with no size or a broken price is not a trade: skip it
        // instead of writing a row at price 0.
        if !(lots > 0.0 && entry.is_finite() && exit.is_finite() && entry > 0.0 && exit > 0.0) {
            continue;
        }
        let symbol = trade["symbol"].as_str().unwrap_or("");
        if symbol.is_empty() {
            continue;
        }
        let gross = (exit - entry) * if long { 1.0 } else { -1.0 } * lots * contract;
        // The journal stores costs as negative numbers and `net = gross +
        // commission + swap`, like a broker import; do not invent a sign.
        let commission = -(commission_per_lot * lots);
        let closed_at = trade["closedAt"].as_i64();
        let close_time_unknown = i64::from(closed_at.is_none());
        let ticks_of = |price: &Value| {
            price
                .as_f64()
                .filter(|price| price.is_finite() && *price > 0.0)
                .map(|price| (price / tick).round() as i64)
        };
        let id = sha256_hex(format!("{run_id}:{index}").as_bytes());
        let inserted = sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, closed_at, \
             status, tick_size, lots_total, entry_avg, exit_avg, gross, commission, swap, net, \
             mae, mfe, source, run_id, close_time_unknown, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'closed', ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, 'backtest', ?, ?, ?, ?) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&id[..32])
        .bind(if account.is_empty() { None } else { Some(account) })
        .bind(format!("{run_id}:{index}"))
        .bind(symbol)
        .bind(if long { "buy" } else { "sell" })
        .bind(trade["openedAt"].as_i64().unwrap_or(0))
        .bind(closed_at)
        .bind(&tick_text)
        .bind(lots)
        .bind((entry / tick).round() as i64)
        .bind((exit / tick).round() as i64)
        .bind(gross)
        .bind(commission)
        .bind(gross + commission)
        .bind(ticks_of(&trade["mae"]))
        .bind(ticks_of(&trade["mfe"]))
        .bind(run_id)
        .bind(close_time_unknown)
        .bind(crate::now_seconds())
        .bind(crate::now_seconds())
        .execute(&mut *transaction)
        .await
        .map_err(|error| error.to_string())?
        .rows_affected();
        written += inserted as usize;
    }
    transaction
        .commit()
        .await
        .map_err(|error| error.to_string())?;
    Ok(written)
}

/// A run id is the one a `Store` wrote: digits and a `-N` suffix at most.
fn valid_run_id(id: &str) -> bool {
    let tail = id.strip_prefix("run").unwrap_or_default();
    !tail.is_empty()
        && tail
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
}

/// A unique scratch directory for the tests, without a `tempfile` dependency.
#[cfg(test)]
fn scratch() -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ocd-lab-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).expect("scratch");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> JobRequest {
        JobRequest {
            source: "strategy({ id: \"t\", name: \"t\", onStep(c) {} });".into(),
            config: json!({
                "symbol": "EURUSD",
                "stepSeconds": 60,
                "steps": [{ "time": 1_700_000_040, "open": 1.1, "high": 1.1, "low": 1.1, "close": 1.1, "volume": 1.0 }],
            }),
        }
    }

    #[test]
    fn a_strategy_save_is_a_commit_and_an_identical_save_is_not() {
        let dir = scratch();
        let store = Store::new(&dir);
        store
            .save_strategy("scalp", "strategy({ id: 's', name: 's' });")
            .unwrap();
        let first = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        store
            .save_strategy("scalp", "strategy({ id: 's', name: 's', onStep(c) {} });")
            .unwrap();
        let second = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        assert_ne!(first, second, "an edit is a commit");
        store
            .save_strategy("scalp", "strategy({ id: 's', name: 's', onStep(c) {} });")
            .unwrap();
        let third = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        assert_eq!(second, third, "identical bytes must not commit");
        assert_eq!(
            store.strategy("scalp").as_deref(),
            Some("strategy({ id: 's', name: 's', onStep(c) {} });")
        );
        assert!(store.save_strategy("../etc/passwd", "x").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_run_hashes_the_same_and_a_rerun_returns_its_inputs() {
        let dir = scratch();
        let store = Store::new(&dir);
        let request = job();
        let report = json!({ "ok": true, "fills": [], "orders": [], "trades": [], "account": { "balance": 1 } });
        let first = store.record(&request, &report).unwrap();
        let second = store.record(&request, &report).unwrap();
        let one = store.get(&first).unwrap();
        let two = store.get(&second).unwrap();
        assert_eq!(one["resultHash"], two["resultHash"]);
        assert_eq!(one["strategy"]["hash"], job_hash(&request.source));
        let again = store.rerun(&first).unwrap();
        assert_eq!(again.source, request.source);
        assert_eq!(again.config["steps"].as_array().unwrap().len(), 1);
        assert!(store.list().len() >= 2);
        assert!(
            store.list()[0].get("config").is_none(),
            "a list entry is brief"
        );
        // A report that did not complete is a failed experiment, not a done one.
        let failed = json!({ "ok": false, "error": "compile: boom", "fills": [], "orders": [], "trades": [] });
        let third = store.record(&request, &failed).unwrap();
        assert_eq!(store.get(&third).unwrap()["state"], json!("failed"));
        assert_eq!(
            store.get(&third).unwrap()["summary"]["error"],
            json!("compile: boom")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_repository_survives_a_copy() {
        let dir = scratch();
        let store = Store::new(&dir);
        let request = job();
        let report = json!({ "ok": true, "fills": [], "orders": [], "trades": [], "account": {} });
        let id = store.record(&request, &report).unwrap();
        let copy = scratch();
        copy_tree(&dir, &copy);
        let restored = Store::new(&copy);
        assert_eq!(
            restored.get(&id).unwrap()["resultHash"],
            store.get(&id).unwrap()["resultHash"]
        );
        restored
            .save_strategy("after-restore", "strategy({ id: 'a', name: 'a' });")
            .expect("the copied repository still commits");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&copy);
    }

    fn job_hash(source: &str) -> String {
        sha256_hex(source.as_bytes())
    }

    fn copy_tree(from: &Path, to: &Path) {
        for entry in fs::read_dir(from).expect("read") {
            let entry = entry.expect("entry");
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                fs::create_dir_all(&target).expect("dir");
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target).expect("file");
            }
        }
    }
}

//! Reproducible experiment records (docs/ROADMAP.md → 56.8).
//!
//! A finished run writes `runs/<id>/run.json`, `trades.json` and a small
//! `summary.json` (the list's view) into a git repository under `OCD_LAB_DIR`
//! (`/data/lab`), and every write is a commit: the strategy source, its parameters and the result hash of each run
//! are in history, so "re-run" either reproduces the numbers or the history
//! shows what changed. The `git` binary does the versioning; there is no new
//! crate and no second store. Every record carries its owner's `userId` and
//! every read filters by it; legacy records are assigned to the owner at
//! startup.
//!
//! Strategies live in `strategies/<userId>/<name>.js`. A save writes the file
//! and commits only when the bytes changed, so an editor that saves without
//! editing does not fill the log.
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
    // `trials` and `holdout` say how the config was chosen, not what it runs:
    // a sweep trial and the same run submitted once must hash alike. The
    // internal hash metadata of 56.5b is not part of the strategy report.
    let mut config = config.clone();
    if let Some(object) = config.as_object_mut() {
        object.remove("trials");
        object.remove("holdout");
    }
    let mut report = report.clone();
    if let Some(object) = report.as_object_mut() {
        object.remove("_sourceHash");
        object.remove("_strippedHash");
    }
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
/// path is one that `strategies/<userId>/<name>.js` can always name.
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

    fn strategy_path(user_id: i64, name: &str) -> String {
        format!("{STRATEGIES}/{user_id}/{name}.js")
    }

    /// Writes a strategy and commits the edit; returns the commit the file is
    /// at. Saving identical bytes leaves the log alone.
    pub fn save_strategy(&self, user_id: i64, name: &str, source: &str) -> Result<String, String> {
        if !valid_name(name) {
            return Err(format!(
                "`{name}` is not a strategy name (lowercase, digits, dashes)"
            ));
        }
        let _write = LAB_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        self.ensure()?;
        // A crash between the writes and the commit leaves a run the list
        // shows and history never recorded. The next record commits it.
        self.recover()?;
        let dir = self.root.join(STRATEGIES).join(user_id.to_string());
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let path = Self::strategy_path(user_id, name);
        let full = self.root.join(&path);
        if fs::read_to_string(&full).ok().as_deref() != Some(source) {
            fs::write(&full, source).map_err(|error| error.to_string())?;
            self.commit(&[&path], &format!("strategy: {name}"))?;
        }
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn strategy(&self, user_id: i64, name: &str) -> Option<String> {
        if !valid_name(name) {
            return None;
        }
        fs::read_to_string(self.root.join(Self::strategy_path(user_id, name))).ok()
    }

    /// Writes a finished run and commits it; returns the run id.
    pub fn record(
        &self,
        user_id: Option<i64>,
        request: &JobRequest,
        report: &Value,
    ) -> Result<String, String> {
        let _write = LAB_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        self.ensure()?;
        // A crash between the writes and the commit leaves a run the list
        // shows and history never recorded. The next record commits it.
        self.recover()?;
        let source_hash = sha256_hex(request.source.as_bytes());
        // 56.5b: the source and the stripped output are both fingerprinted.
        // Direct calls with plain JavaScript fall back to the source bytes.
        let stripped_hash = report
            .get("_strippedHash")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // Claim the directory atomically: two processes in the same second must
        // not write into one run folder.
        let (id, dir) = self.reserve()?;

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
            "userId": user_id,
            "createdAt": crate::now_seconds(),
            "state": if report["ok"].as_bool() == Some(true) { "done" } else { "failed" },
            "strategy": {
                "name": config["strategy"].as_str(),
                "hash": source_hash,
                "sourceHash": source_hash,
                "strippedHash": stripped_hash,
                "source": request.source,
            },
            "parameters": config["inputs"].clone(),
            // The sweep size, printed in every report (56.10). A one-off run has
            // no counter; a direct post cannot store a non-number.
            "trials": config["trials"].as_u64(),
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
            "userId": record["userId"],
            "createdAt": record["createdAt"],
            "state": record["state"],
            "strategy": {
                "name": record["strategy"]["name"],
                "hash": record["strategy"]["hash"],
                "sourceHash": record["strategy"]["sourceHash"],
                "strippedHash": record["strategy"]["strippedHash"],
            },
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

    /// The listed view for one user: newest first, from `summary.json` only.
    pub fn list(&self, user_id: i64) -> Vec<Value> {
        let mut runs: Vec<Value> = fs::read_dir(self.root.join(RUNS))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .filter_map(|entry| fs::read_to_string(entry.path().join("summary.json")).ok())
                    .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
                    .filter(|summary| summary["userId"].as_i64() == Some(user_id))
                    .collect()
            })
            .unwrap_or_default();
        runs.sort_by(|left, right| right["id"].as_str().cmp(&left["id"].as_str()));
        runs
    }

    /// One run owned by `user_id`, with its trade list. A missing
    /// `trades.json` is an empty list, not a missing run: the record exists
    /// and can still be re-run.
    pub fn get(&self, user_id: i64, id: &str) -> Option<Value> {
        if !valid_run_id(id) {
            return None;
        }
        let dir = self.root.join(RUNS).join(id);
        let mut run: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("run.json")).ok()?).ok()?;
        if run["userId"].as_i64() != Some(user_id) {
            return None;
        }
        run["trades"] = fs::read_to_string(dir.join("trades.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Some(run)
    }

    /// The job a re-run submits: the recorded source and config, unchanged.
    pub fn rerun(&self, user_id: i64, id: &str) -> Result<JobRequest, String> {
        let run = self
            .get(user_id, id)
            .ok_or_else(|| format!("no run `{id}`"))?;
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

    /// Startup backfill (70.29): pre-account records lack `userId` and
    /// strategies lived at `strategies/<name>.js`; assign both to the owner.
    /// Idempotent: already-owned records are left alone.
    pub fn backfill_owner(&self, owner_id: i64) -> Result<(), String> {
        if !self.root.exists() {
            return Ok(());
        }
        let _write = LAB_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        self.ensure()?;
        let mut changed = Vec::new();
        if let Ok(entries) = fs::read_dir(self.root.join(RUNS)) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !valid_run_id(&id) {
                    continue;
                }
                // The summary is the tiny file `list` reads; checking it first
                // keeps startup cheap for the multi-megabyte run.json files.
                let summary_path = entry.path().join("summary.json");
                let mut summary = fs::read_to_string(&summary_path)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
                if summary
                    .as_ref()
                    .is_some_and(|value| value["userId"].as_i64().is_some())
                {
                    continue;
                }
                let run_path = entry.path().join("run.json");
                if let Ok(text) = fs::read_to_string(&run_path) {
                    if let Ok(mut run) = serde_json::from_str::<Value>(&text) {
                        if run["userId"].as_i64().is_none() {
                            run["userId"] = json!(owner_id);
                            fs::write(
                                &run_path,
                                serde_json::to_vec_pretty(&run)
                                    .map_err(|error| error.to_string())?,
                            )
                            .map_err(|error| error.to_string())?;
                            changed.push(format!("{RUNS}/{id}/run.json"));
                        }
                    }
                }
                if let Some(mut summary) = summary.take() {
                    if summary["userId"].as_i64().is_none() {
                        summary["userId"] = json!(owner_id);
                        fs::write(
                            &summary_path,
                            serde_json::to_vec_pretty(&summary)
                                .map_err(|error| error.to_string())?,
                        )
                        .map_err(|error| error.to_string())?;
                        changed.push(format!("{RUNS}/{id}/summary.json"));
                    }
                }
            }
        }
        if !changed.is_empty() {
            let paths: Vec<&str> = changed.iter().map(String::as_str).collect();
            self.commit(&paths, "lab: assign legacy runs to the owner")?;
        }
        let mut moved = false;
        if let Ok(entries) = fs::read_dir(self.root.join(STRATEGIES)) {
            for entry in entries.filter_map(|entry| entry.ok()) {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !valid_name(name) || path.extension().and_then(|ext| ext.to_str()) != Some("js")
                {
                    continue;
                }
                let dest_dir = self.root.join(STRATEGIES).join(owner_id.to_string());
                fs::create_dir_all(&dest_dir).map_err(|error| error.to_string())?;
                let mut dest = dest_dir.join(path.file_name().expect("file name"));
                if dest.exists() {
                    // Never overwrite the owner's current file and never
                    // abort the whole move: keep the old source beside it.
                    let mut round = 1;
                    loop {
                        let suffix = if round == 1 {
                            "-legacy".to_owned()
                        } else {
                            format!("-legacy-{round}")
                        };
                        let stem: String = name.chars().take(64 - suffix.len()).collect();
                        let candidate = dest_dir.join(format!("{stem}{suffix}.js"));
                        if !candidate.exists() {
                            dest = candidate;
                            break;
                        }
                        round += 1;
                    }
                }
                fs::rename(&path, &dest).map_err(|error| error.to_string())?;
                moved = true;
            }
        }
        if moved {
            self.commit(&[STRATEGIES], "lab: assign legacy strategies to the owner")?;
        }
        Ok(())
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

    /// Commits run folders an interrupted `record` left behind.
    fn recover(&self) -> Result<(), String> {
        self.git(&["add", "--", RUNS])?;
        if self.git(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(());
        }
        self.git(&[
            "commit",
            "-q",
            "-m",
            "runs: recover an unfinished record",
            "--",
            RUNS,
        ])?;
        Ok(())
    }

    /// Creates the run's directory, retrying while the name is taken.
    fn reserve(&self) -> Result<(String, std::path::PathBuf), String> {
        let runs = self.root.join(RUNS);
        let base = format!("run{}", crate::now_seconds());
        for round in 1..10_000 {
            let id = if round == 1 {
                base.clone()
            } else {
                format!("{base}-{round}")
            };
            let dir = runs.join(&id);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok((id, dir)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.to_string()),
            }
        }
        Err("no free run id".to_owned())
    }
}

/// One trade as the report and the journal value it: the run's own spec and
/// commission, never a second model. Returns `(gross, net)`.
fn costed(trade: &Value, contract: f64, commission: f64) -> (f64, f64) {
    let long = trade["side"].as_str() == Some("long");
    let lots = trade["lots"].as_f64().unwrap_or(0.0);
    let entry = trade["entry"].as_f64().unwrap_or(0.0);
    let exit = trade["exit"].as_f64().unwrap_or(0.0);
    let gross = (exit - entry) * if long { 1.0 } else { -1.0 } * lots * contract;
    // A closed slice paid two deals: the entry that opened it and the exit that
    // closed it. The port charges `commissionPerLot` on each, so the net here
    // must too, or a run's report is rosier than its own balance.
    let fees = commission * lots * 2.0;
    (gross, gross - fees)
}

/// The trade's R when the strategy attached a stop at entry: net money over the
/// money that stop put at risk. No stop, no honest denominator, so `None`.
fn r_multiple(trade: &Value, contract: f64, commission: f64) -> Option<f64> {
    let risk = trade["risk"].as_f64().filter(|risk| *risk > 0.0)?;
    let lots = trade["lots"].as_f64().filter(|lots| *lots > 0.0)?;
    let at_risk = risk * lots * contract;
    if at_risk <= 0.0 || !at_risk.is_finite() {
        return None;
    }
    let (_, net) = costed(trade, contract, commission);
    Some(net / at_risk)
}

/// The engine's own input list, oldest first. Open trades do not appear: a
/// run's report is over closed slices, exactly like the journal's.
pub fn trade_results(run: &Value) -> Vec<oc_core::journal_stats::TradeResult> {
    // No declared contract, no money: `report` says so instead of guessing.
    let Some(contract) = run["config"]["spec"]["contractSize"].as_f64() else {
        return Vec::new();
    };
    let commission = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    run["trades"]
        .as_array()
        .map(|trades| {
            trades
                .iter()
                .filter_map(|trade| {
                    let (gross, net) = costed(trade, contract, commission);
                    Some(oc_core::journal_stats::TradeResult {
                        opened_at: trade["openedAt"].as_i64()?,
                        closed_at: trade["closedAt"].as_i64(),
                        close_time_unknown: trade["closedAt"].is_null(),
                        entry_time_unknown: false,
                        // A backtest's costs come from its own profile, not a
                        // venue deal, so they are never unknown.
                        costs_unknown: false,
                        gross,
                        net,
                        r_multiple: r_multiple(trade, contract, commission),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The 56.9 report: the stats engine over the run's trades, the same numbers
/// grouped by session, hour and weekday (UTC, because a run has no account
/// timezone), and the trade list with MAE/MFE where the port kept them.
pub fn report(run: &Value) -> Result<Value, String> {
    // Money needs the contract the record declared. A record that never named
    // one is refused by name (56.13): a report-shaped answer with an empty
    // stats object would be read as a losing run, not as a missing contract.
    let Some(contract) = run["config"]["spec"]["contractSize"].as_f64() else {
        return Err(
            "the record does not declare config.spec.contractSize, so its gross, net and R cannot be computed"
                .to_owned(),
        );
    };
    let trades = trade_results(run);
    let stats = oc_core::journal_stats::summarize(&trades);
    let mut by_session: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    let mut by_hour: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    let mut by_weekday: std::collections::BTreeMap<String, Vec<_>> = Default::default();
    // The session table of 38.x, first match in its own order. A run has no
    // account timezone, so every group here is UTC.
    let sessions = oc_core::sessions::Sessions::defaults();
    for trade in &trades {
        let ts = trade.opened_at;
        let session = sessions
            .list()
            .iter()
            .find(|session| session.contains(ts))
            .map(|session| session.id.clone())
            .unwrap_or_else(|| "none".to_owned());
        by_session.entry(session).or_default().push(trade.clone());
        let hour = oc_core::sessions::hour_of_day_in("UTC", ts)
            .map(|hour| hour.to_string())
            .unwrap_or_else(|| "none".to_owned());
        by_hour.entry(hour).or_default().push(trade.clone());
        let weekday = oc_core::sessions::weekday_in("UTC", ts)
            .map(|day| day.to_string())
            .unwrap_or_else(|| "none".to_owned());
        by_weekday.entry(weekday).or_default().push(trade.clone());
    }
    let group = |groups: std::collections::BTreeMap<String, Vec<_>>| {
        groups
            .into_iter()
            .map(|(key, trades)| {
                json!({ "key": key, "stats": oc_core::journal_stats::summarize(&trades) })
            })
            .collect::<Vec<_>>()
    };
    let commission = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    let list: Vec<Value> = run["trades"]
        .as_array()
        .map(|trades| {
            trades
                .iter()
                .map(|trade| {
                    let (gross, net) = costed(trade, contract, commission);
                    json!({
                        "symbol": trade["symbol"],
                        "side": trade["side"],
                        "lots": trade["lots"],
                        "entry": trade["entry"],
                        "exit": trade["exit"],
                        "openedAt": trade["openedAt"],
                        "closedAt": trade["closedAt"],
                        "gross": gross,
                        "net": net,
                        "mfe": trade["mfe"],
                        "mae": trade["mae"],
                        "r": r_multiple(trade, contract, commission),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "run": run["id"],
        "strategy": run["strategy"],
        "symbol": run["symbol"],
        "resultHash": run["resultHash"],
        "trials": run["trials"],
        "stats": stats,
        "groups": { "session": group(by_session), "hour": group(by_hour), "weekday": group(by_weekday) },
        "trades": list,
    }))
}

/// `GET /api/backtest/runs/{id}/report`: the report of 56.9 over one record.
pub async fn report_route(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    report_for(&state, user_id, &id).map(axum::Json)
}

/// The report for one user's run, shared by HTTP and MCP.
pub(crate) fn report_for(
    state: &crate::AppState,
    user_id: i64,
    id: &str,
) -> Result<Value, crate::auth::ApiError> {
    let run = state.lab().get(user_id, id).ok_or_else(|| {
        crate::auth::ApiError::new(axum::http::StatusCode::NOT_FOUND, "no_run", "unknown run")
    })?;
    // 56.13: a record without a contract size is refused by name, so a client
    // shows the reason instead of an empty report.
    report(&run).map_err(|reason| {
        crate::auth::ApiError::new(axum::http::StatusCode::CONFLICT, "no_contract_size", reason)
    })
}

/// `GET /api/backtest/runs`: every recorded experiment of the caller, newest first.
pub async fn list(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    Ok(axum::Json(json!({ "runs": state.lab().list(user_id) })))
}

/// `GET /api/backtest/runs/{id}`: the record, its trade list and the config a
/// re-run would submit.
pub async fn get(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    state
        .lab()
        .get(user_id, &id)
        .map(axum::Json)
        .ok_or_else(|| {
            crate::auth::ApiError::new(axum::http::StatusCode::NOT_FOUND, "no_run", "unknown run")
        })
}

/// `POST /api/backtest/runs/{id}/rerun`: queue the recorded job again. The
/// numbers must match the record's `resultHash`; a diff is the run's answer.
pub async fn rerun(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let request = state
        .lab()
        .rerun(user_id, &id)
        .map_err(|error| crate::auth::ApiError::new(StatusCode::NOT_FOUND, "no_run", error))?;
    let job = state
        .backtest()
        .submit(request, Some(user_id))
        .map_err(|refused| refused.api_error())?;
    Ok(axum::Json(json!({ "id": job })))
}

/// `GET /api/backtest/strategies/{name}`: the file the repository holds.
pub async fn strategy(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    state
        .lab()
        .strategy(user_id, &name)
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
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(name): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let source = body["source"].as_str().ok_or_else(|| {
        crate::auth::ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`source` is required",
        )
    })?;
    let commit = state
        .lab()
        .save_strategy(user_id, &name, source)
        .map_err(|error| {
            crate::auth::ApiError::new(StatusCode::BAD_REQUEST, "bad_strategy", error)
        })?;
    Ok(axum::Json(json!({ "name": name, "commit": commit })))
}

/// `POST /api/backtest/runs/{id}/journal`: copy the run's closed trades into the
/// journal with `source=backtest` and the run id. Re-importing is a no-op.
pub async fn journal(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Result<axum::Json<Value>, crate::auth::ApiError> {
    use axum::http::StatusCode;
    let user_id =
        crate::auth::acting_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let Some(account) = body["account"].as_str() else {
        return Err(crate::auth::ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "`account` is required",
        ));
    };
    // 69.3: a run imports only into the caller's own account (or none).
    if !account.is_empty() {
        let owner = account_owner(&state.pool, account)
            .await
            .map_err(crate::auth::ApiError::internal)?;
        account_permitted(owner, user_id).map_err(|message| {
            crate::auth::ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
        })?;
    }
    let run = state.lab().get(user_id, &id).ok_or_else(|| {
        crate::auth::ApiError::new(StatusCode::NOT_FOUND, "no_run", "unknown run")
    })?;
    let written = import(&state.pool, &id, account, user_id, &run)
        .await
        .map_err(crate::auth::ApiError::internal)?;
    Ok(axum::Json(json!({ "imported": written })))
}

async fn account_owner(
    pool: &sqlx::SqlitePool,
    account: &str,
) -> Result<Option<Option<i64>>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(pool)
        .await
}

/// A named account has to exist and belong to the caller. An empty account is
/// the "no account" import and is always allowed.
fn account_permitted(owner: Option<Option<i64>>, user_id: i64) -> Result<(), String> {
    match owner {
        Some(Some(row_user)) if row_user == user_id => Ok(()),
        Some(_) => Err("that account is not yours".to_owned()),
        None => Err("no such account".to_owned()),
    }
}

/// The journal rows behind the route, pure enough to test: one closed trade
/// per closed position slice, at the run's own prices and contract size.
pub async fn import(
    pool: &sqlx::SqlitePool,
    run_id: &str,
    account: &str,
    user_id: i64,
    run: &Value,
) -> Result<usize, String> {
    if !account.is_empty() {
        let owner = account_owner(pool, account)
            .await
            .map_err(|error| error.to_string())?;
        account_permitted(owner, user_id)?;
    }
    let Some(tick) = run["config"]["spec"]["tickSize"].as_f64() else {
        return Err(format!(
            "run `{run_id}` does not declare config.spec.tickSize"
        ));
    };
    if !(tick.is_finite() && tick > 0.0) {
        return Err(format!("run `{run_id}` has no usable config.spec.tickSize"));
    }
    let Some(contract) = run["config"]["spec"]["contractSize"].as_f64() else {
        return Err(format!(
            "run `{run_id}` does not declare config.spec.contractSize"
        ));
    };
    if !(contract.is_finite() && contract > 0.0) {
        return Err(format!(
            "run `{run_id}` has no usable config.spec.contractSize"
        ));
    }
    let commission_per_lot = run["config"]["costs"]["commissionPerLot"]
        .as_f64()
        .unwrap_or(0.0);
    if !commission_per_lot.is_finite() {
        return Err(format!(
            "run `{run_id}` has a non-finite config.costs.commissionPerLot"
        ));
    }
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
        if !(lots.is_finite()
            && lots > 0.0
            && entry.is_finite()
            && exit.is_finite()
            && entry > 0.0
            && exit > 0.0)
        {
            continue;
        }
        let symbol = trade["symbol"].as_str().unwrap_or("");
        if symbol.is_empty() {
            continue;
        }
        // The journal stores costs as negative numbers and `net = gross +
        // commission + swap`, like a broker import; do not invent a sign. A
        // closed slice paid the entry deal and the exit deal.
        let (gross, net) = costed(trade, contract, commission_per_lot);
        let commission = net - gross;
        let closed_at = trade["closedAt"].as_i64();
        let close_time_unknown = i64::from(closed_at.is_none());
        let ticks_of = |price: &Value| -> Option<i64> {
            let price = price
                .as_f64()
                .filter(|price| price.is_finite() && *price > 0.0)?;
            let ticks = (price / tick).round();
            // A cast at or above i64::MAX saturates in Rust; such a price is
            // not a real tick count, so treat it like any other broken price.
            if !ticks.is_finite() || ticks < 1.0 || ticks >= i64::MAX as f64 {
                return None;
            }
            Some(ticks as i64)
        };
        let (Some(entry_ticks), Some(exit_ticks)) =
            (ticks_of(&trade["entry"]), ticks_of(&trade["exit"]))
        else {
            continue;
        };
        let id = sha256_hex(format!("{user_id}:{account}:{run_id}:{index}").as_bytes());
        let inserted = sqlx::query(
            "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, closed_at, \
             status, tick_size, lots_total, entry_avg, exit_avg, gross, commission, swap, net, \
             mae, mfe, source, run_id, close_time_unknown, created_at, updated_at, user_id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'closed', ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, 'backtest', ?, ?, ?, ?, ?) \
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
        .bind(entry_ticks)
        .bind(exit_ticks)
        .bind(gross)
        .bind(commission)
        .bind(net)
        .bind(ticks_of(&trade["mae"]))
        .bind(ticks_of(&trade["mfe"]))
        .bind(run_id)
        .bind(close_time_unknown)
        .bind(crate::now_seconds())
        .bind(crate::now_seconds())
        .bind(user_id)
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
pub(crate) fn scratch() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ocd-lab-{}-{stamp}-{seq}", std::process::id()));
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
                "spec": { "tickSize": 0.0001, "contractSize": 100_000.0 },
            }),
        }
    }

    #[test]
    fn a_strategy_save_is_a_commit_and_an_identical_save_is_not() {
        let dir = scratch();
        let store = Store::new(&dir);
        store
            .save_strategy(1, "scalp", "strategy({ id: 's', name: 's' });")
            .unwrap();
        let first = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        store
            .save_strategy(
                1,
                "scalp",
                "strategy({ id: 's', name: 's', onStep(c) {} });",
            )
            .unwrap();
        let second = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        assert_ne!(first, second, "an edit is a commit");
        store
            .save_strategy(
                1,
                "scalp",
                "strategy({ id: 's', name: 's', onStep(c) {} });",
            )
            .unwrap();
        let third = store.git(&["rev-list", "--count", "HEAD"]).unwrap();
        assert_eq!(second, third, "identical bytes must not commit");
        assert_eq!(
            store.strategy(1, "scalp").as_deref(),
            Some("strategy({ id: 's', name: 's', onStep(c) {} });")
        );
        assert!(store.save_strategy(1, "../etc/passwd", "x").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfill_keeps_a_colliding_legacy_strategy_under_a_new_name() {
        let dir = scratch();
        let store = Store::new(&dir);
        store.ensure().unwrap();
        store
            .save_strategy(1, "scalp", "strategy({ id: 'owned', name: 'scalp' });")
            .unwrap();
        fs::write(
            dir.join("strategies/scalp.js"),
            "strategy({ id: 'legacy', name: 'scalp' });",
        )
        .unwrap();
        fs::write(
            dir.join("strategies/other.js"),
            "strategy({ id: 'other', name: 'other' });",
        )
        .unwrap();
        store.git(&["add", "--", STRATEGIES]).unwrap();
        store
            .git(&["commit", "-q", "-m", "legacy strategies", "--", STRATEGIES])
            .unwrap();

        store.backfill_owner(1).unwrap();

        assert!(
            store.strategy(1, "scalp").unwrap().contains("id: 'owned'"),
            "the owner's current strategy must stay in place"
        );
        assert_eq!(
            store.strategy(1, "scalp-legacy").as_deref(),
            Some("strategy({ id: 'legacy', name: 'scalp' });"),
            "the colliding legacy file must stay reachable under a free name"
        );
        assert!(
            store.strategy(1, "other").is_some(),
            "a collision must not stop the rest of the backfill"
        );
        assert!(!dir.join("strategies/scalp.js").exists());
        assert!(!dir.join("strategies/other.js").exists());
        assert_eq!(
            store.git(&["status", "--porcelain"]).unwrap(),
            "",
            "the backfill commits its moves"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backfill_repairs_a_run_whose_summary_lost_its_owner() {
        let dir = scratch();
        let store = Store::new(&dir);
        let request = job();
        let answer = json!({
            "ok": true, "fills": [], "orders": [], "trades": [], "account": { "balance": 1 }
        });
        let id = store.record(Some(1), &request, &answer).unwrap();
        let summary_path = dir.join(RUNS).join(&id).join("summary.json");
        let mut summary: Value =
            serde_json::from_str(&fs::read_to_string(&summary_path).unwrap()).unwrap();
        summary.as_object_mut().unwrap().remove("userId");
        fs::write(&summary_path, serde_json::to_vec_pretty(&summary).unwrap()).unwrap();

        store.backfill_owner(1).unwrap();

        let listed = store.list(1);
        assert!(
            listed.iter().any(|run| run["id"] == json!(id)),
            "the repaired run is listed: {listed:?}"
        );
        let repaired = store.get(1, &id).expect("run.json already has its owner");
        assert_eq!(repaired["userId"], json!(1));
        assert_eq!(
            store.git(&["status", "--porcelain"]).unwrap(),
            "",
            "the repair commits the summary"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_run_hashes_the_same_and_a_rerun_returns_its_inputs() {
        let dir = scratch();
        let store = Store::new(&dir);
        let request = job();
        let report = json!({ "ok": true, "fills": [], "orders": [], "trades": [], "account": { "balance": 1 } });
        let first = store.record(Some(1), &request, &report).unwrap();
        let second = store.record(Some(1), &request, &report).unwrap();
        let one = store.get(1, &first).unwrap();
        let two = store.get(1, &second).unwrap();
        assert_eq!(one["resultHash"], two["resultHash"]);
        assert_eq!(one["strategy"]["hash"], job_hash(&request.source));
        assert!(
            one["strategy"]["strippedHash"].is_null(),
            "a direct record without stripped metadata must not fake the hash"
        );
        let again = store.rerun(1, &first).unwrap();
        assert_eq!(again.source, request.source);
        assert_eq!(again.config["steps"].as_array().unwrap().len(), 1);
        assert!(store.list(1).len() >= 2);
        assert!(
            store.list(1)[0].get("config").is_none(),
            "a list entry is brief"
        );
        // A report that did not complete is a failed experiment, not a done one.
        let failed = json!({ "ok": false, "error": "compile: boom", "fills": [], "orders": [], "trades": [] });
        let third = store.record(Some(1), &request, &failed).unwrap();
        assert_eq!(store.get(1, &third).unwrap()["state"], json!("failed"));
        assert_eq!(
            store.get(1, &third).unwrap()["summary"]["error"],
            json!("compile: boom")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_report_is_the_stats_engine_over_the_same_trades() {
        let run = json!({
            "id": "run1",
            "config": {
                "spec": { "tickSize": 0.00001, "contractSize": 100000.0 },
                "costs": { "commissionPerLot": 2.0 },
            },
            "trades": [
                { "symbol": "EURUSD", "side": "long", "lots": 0.5, "entry": 1.1, "exit": 1.106,
                  "openedAt": 1_700_000_000, "closedAt": 1_700_000_600, "mfe": 0.008, "mae": 0.002,
                  "risk": 0.005 },
                { "symbol": "EURUSD", "side": "short", "lots": 1.0, "entry": 1.11, "exit": 1.12,
                  "openedAt": 1_700_046_800, "closedAt": 1_700_050_000 },
                { "symbol": "EURUSD", "side": "long", "lots": 0.25, "entry": 1.1, "exit": 1.103,
                  "openedAt": 1_700_060_800, "closedAt": 1_700_064_000 },
            ],
        });
        let engine = oc_core::journal_stats::summarize(&trade_results(&run));
        let report = report(&run).expect("the record declares a contract");
        assert_eq!(report["stats"], serde_json::to_value(&engine).unwrap());
        assert_eq!(engine.count, 3);
        assert_eq!(engine.wins, 2);
        assert!(
            engine.profit_factor.unwrap() < 1.0,
            "one loss outweighs two wins"
        );
        assert_eq!(report["trades"].as_array().unwrap().len(), 3);
        assert!(
            report["groups"]["session"].as_array().unwrap().len() >= 2,
            "the three opens are in three session windows"
        );
        // The money is the journal's own arithmetic, not a second model; a
        // closed slice pays the entry deal and the exit deal.
        let first = &report["trades"][0];
        assert!((first["gross"].as_f64().unwrap() - 300.0).abs() < 1e-9);
        assert!((first["net"].as_f64().unwrap() - 298.0).abs() < 1e-9);
        // R is that net over the money the initial stop put at risk.
        let r = 298.0 / (0.005 * 0.5 * 100_000.0);
        assert!((first["r"].as_f64().unwrap() - r).abs() < 1e-9);
        assert!((engine.avg_r - r).abs() < 1e-9);
        // A slice without a stop has no R rather than a fabricated zero.
        assert!(report["trades"][1]["r"].is_null());
    }

    #[test]
    fn a_sweep_records_its_trial_counter_in_the_run_and_the_report() {
        let dir = scratch();
        let store = Store::new(&dir);
        let mut request = job();
        request.config["trials"] = json!(3);
        let answer = json!({
            "ok": true, "fills": [], "orders": [], "trades": [],
            "account": { "balance": 1 },
        });
        let id = store.record(Some(1), &request, &answer).unwrap();
        let run = store.get(1, &id).unwrap();
        assert_eq!(run["trials"], json!(3), "the record keeps the sweep size");
        assert_eq!(
            report(&run).expect("report")["trials"],
            json!(3),
            "every report prints how many parameter sets were tried"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_repository_survives_a_copy() {
        let dir = scratch();
        let store = Store::new(&dir);
        let request = job();
        let report = json!({ "ok": true, "fills": [], "orders": [], "trades": [], "account": {} });
        let id = store.record(Some(1), &request, &report).unwrap();
        let copy = scratch();
        copy_tree(&dir, &copy);
        let restored = Store::new(&copy);
        assert_eq!(
            restored.get(1, &id).unwrap()["resultHash"],
            store.get(1, &id).unwrap()["resultHash"]
        );
        restored
            .save_strategy(1, "after-restore", "strategy({ id: 'a', name: 'a' });")
            .expect("the copied repository still commits");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&copy);
    }

    #[test]
    fn a_record_without_a_contract_size_is_refused_by_name() {
        // 56.13: an older record may predate `spec.contractSize`. Its money
        // cannot be invented, and an empty stats object would read as a losing
        // run, so the report refuses and says which field is missing.
        let run = json!({
            "id": "run-old",
            "config": { "spec": { "tickSize": 0.00001 } },
            "trades": [
                { "symbol": "EURUSD", "side": "long", "lots": 0.5, "entry": 1.1, "exit": 1.106,
                  "openedAt": 1_700_000_000, "closedAt": 1_700_000_600 },
            ],
        });
        let error = report(&run).expect_err("no contract size, no report");
        assert!(error.contains("spec.contractSize"), "{error}");
    }

    fn import_run() -> Value {
        json!({
            "config": {
                "spec": { "tickSize": 0.00001, "contractSize": 100000.0 },
                "costs": { "commissionPerLot": 2.0 },
            },
            "trades": [{
                "symbol": "EURUSD", "side": "long", "lots": 0.5,
                "entry": 1.1, "exit": 1.106, "openedAt": 100, "closedAt": 200,
            }],
        })
    }

    async fn insert_account(pool: &sqlx::SqlitePool, id: &str, user_id: Option<i64>) {
        sqlx::query(
            "INSERT INTO accounts (id, label, platform, mode, created_at, user_id) \
             VALUES (?, ?, 'paper', 'demo', 1, ?)",
        )
        .bind(id)
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .expect("account");
    }

    #[tokio::test]
    async fn import_refuses_a_missing_or_foreign_account() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        let other = crate::users::create_user(&pool, "other", "pw")
            .await
            .expect("user");
        insert_account(&pool, "mine", Some(owner)).await;
        insert_account(&pool, "theirs", Some(other)).await;
        insert_account(&pool, "legacy", None).await;
        let run = import_run();
        for account in ["missing", "theirs", "legacy"] {
            let error = import(&pool, "run1", account, owner, &run)
                .await
                .expect_err("foreign or missing account");
            assert!(
                error.contains("account"),
                "{account}: expected an account error, got {error}"
            );
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM trades")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(count, 0, "a refused import writes no rows");
        assert_eq!(
            import(&pool, "run1", "mine", owner, &run)
                .await
                .expect("own account"),
            1
        );
    }

    #[tokio::test]
    async fn import_ids_do_not_collide_between_users() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        let other = crate::users::create_user(&pool, "other", "pw")
            .await
            .expect("user");
        insert_account(&pool, "mine", Some(owner)).await;
        insert_account(&pool, "theirs", Some(other)).await;
        let run = import_run();
        assert_eq!(
            import(&pool, "run1", "mine", owner, &run)
                .await
                .expect("owner import"),
            1
        );
        assert_eq!(
            import(&pool, "run1", "theirs", other, &run)
                .await
                .expect("other import"),
            1,
            "another user importing the same run id must get its own row"
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM trades")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn import_refuses_a_run_without_a_valid_contract_spec() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        insert_account(&pool, "mine", Some(owner)).await;
        let mut missing_contract = import_run();
        missing_contract["config"]["spec"]
            .as_object_mut()
            .unwrap()
            .remove("contractSize");
        let mut missing_tick = import_run();
        missing_tick["config"]["spec"]
            .as_object_mut()
            .unwrap()
            .remove("tickSize");
        let mut zero_tick = import_run();
        zero_tick["config"]["spec"]["tickSize"] = json!(0.0);
        let mut negative_contract = import_run();
        negative_contract["config"]["spec"]["contractSize"] = json!(-1.0);
        for (run, needle) in [
            (missing_contract, "contractSize"),
            (missing_tick, "tickSize"),
            (zero_tick, "tickSize"),
            (negative_contract, "contractSize"),
        ] {
            let error = import(&pool, "run1", "mine", owner, &run)
                .await
                .expect_err("bad spec");
            assert!(error.contains(needle), "{needle}: got {error}");
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM trades")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn import_skips_a_price_that_overflows_its_tick_cast() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        insert_account(&pool, "mine", Some(owner)).await;
        let mut run = import_run();
        run["trades"][0]["entry"] = json!(1e20);
        run["trades"][0]["exit"] = json!(1e20);
        assert_eq!(
            import(&pool, "run1", "mine", owner, &run)
                .await
                .expect("bad price is skipped, not saturated"),
            0
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM trades")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(count, 0);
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

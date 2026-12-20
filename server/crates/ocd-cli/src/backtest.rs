//! `ocd-cli backtest run` (docs/ROADMAP.md → 56.11): the box's own engine on
//! the laptop.
//!
//! The run goes through `ocd::backtest::Service`, not around it: the same one
//! running thread, the same indicator prefill, the same memory cap and the same
//! `experiments::Store`, so a heavy sweep on the laptop produces the same result
//! hash and the same repository a run on the box would. The job file is the HTTP
//! route's document (`{source, config}`): its `config` carries the `steps`, i.e.
//! the exported data snapshot.

use ocd::{
    backtest::{memory_cap_from_env, JobRequest, Service},
    experiments::{result_hash, Store},
};

pub struct Options<'a> {
    pub job: &'a str,
    pub lab: Option<&'a str>,
    pub out: Option<&'a str>,
}

pub fn run(options: &Options<'_>) -> Result<(), String> {
    let text = std::fs::read_to_string(options.job)
        .map_err(|error| format!("cannot read {}: {error}", options.job))?;
    let request: JobRequest =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", options.job))?;
    let service = Service::new(memory_cap_from_env());
    let queued = service.submit(request.clone(), None).map_err(|refused| {
        format!("{refused} (raise OCD_BACKTEST_MEMORY_MB to run a bigger job)")
    })?;
    service.run_pending();
    let snapshot = service
        .get(&queued, None)
        .ok_or_else(|| "the queue lost the job".to_owned())?;
    let report = snapshot.report.ok_or_else(|| {
        snapshot
            .error
            .unwrap_or_else(|| "the run produced no report".to_owned())
    })?;
    let hash = result_hash(&request.source, &request.config, &report);
    // The report file first: a bad path must not leave a recorded run whose id
    // the caller never saw.
    if let Some(path) = options.out {
        let bytes = serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| format!("cannot write {path}: {error}"))?;
    }
    // A local lab is optional: with one, the run is recorded exactly as the box
    // records it (git history included).
    let id = match options.lab {
        Some(dir) => Some(Store::new(dir).record(None, &request, &report)?),
        None => None,
    };
    let answer = serde_json::json!({
        "id": id,
        "resultHash": hash,
        "cancelled": report["cancelled"],
        "ok": report["ok"],
        "summary": report["account"],
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&answer).map_err(|error| error.to_string())?
    );
    // The box records a failed strategy too; the exit status is still a failure,
    // or a sweep driver would call every broken strategy a success.
    if report["ok"] != serde_json::json!(true) {
        return Err(format!(
            "the run did not succeed: {}",
            report["error"].as_str().unwrap_or("no error message")
        ));
    }
    Ok(())
}

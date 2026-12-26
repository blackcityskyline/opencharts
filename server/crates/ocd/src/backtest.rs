//! The backtest runner on the box (docs/ROADMAP.md → 56.7).
//!
//! A job is a strategy source plus the engine's config JSON; the runner queues
//! it behind whatever is already running, refuses one whose data does not fit
//! the box's memory, and evaluates it in QuickJS with the *browser's own*
//! bundle (`server/assets/strategy-host.js`). One host, two places: the numbers
//! a run reports on the box are the numbers the chart would have produced.
//!
//! Long runs are not re-entered per chunk. Re-entering would re-run `init` and
//! start every chunk with an empty history, so the strategy's own step loop is
//! the chunk: it calls back every `PROGRESS_EVERY` steps with the count, and
//! polls the cancel flag there. A cancel therefore lands inside one chunk, not
//! at the end of the run.
//!
//! The indicator cache is keyed by (source hash, params, symbol, range) and is
//! shared by every job: a sweep over one source reuses what the previous pass
//! computed. Accelerators for the eight built-ins live in
//! `oc_core::indicators`; `accelerator` is the whitelist and a fixture decides
//! membership, so this module never has to trust a name.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use axum::extract::{Path, State as AxumState};
use axum::http::StatusCode;
use axum::Json;

use crate::auth::ApiError;
use crate::AppState;

/// The bundle `scripts/bundle-strategy-host.mjs` writes and commits.
const HOST_BUNDLE: &str = include_str!("../../../assets/strategy-host.js");

/// A 1.6 GB box that also serves the terminal and nginx: 192 MB of strategy
/// data at a time, and one running job, is the budget a pass may use.
pub const DEFAULT_MEMORY_CAP: usize = 192 * 1024 * 1024;

/// Active jobs the queue holds (queued or running); each keeps its own config
/// in RAM. Finished jobs keep only their report snapshot, bounded by `KEEP`.
pub const MAX_QUEUE: usize = 32;

/// One strategy step as measured, not as it looks in JSON: the parsed object,
/// the host's series copies and QuickJS's overhead came to ~1 740 B/step on a
/// year of M1 (640 MB for 370 000). A refusal that is a little early is cheaper
/// than an OOM kill on a box someone else is using.
pub const BYTES_PER_STEP: usize = 1_800;

/// Steps between two progress callbacks. The box owns this number, not the
/// submitted config: a client that sets a huge `every` would disable cancel.
pub const PROGRESS_EVERY: u32 = 500;

/// Finished jobs kept with their reports.
pub const KEEP: usize = 50;

/// Server-side ceilings for a run, whatever the submitted config says. The
/// JS output caps are the browser's own numbers; the box's memory cap is
/// `Service::cap`, which `evaluate` applies as the QuickJS heap limit.
pub const RUN_MEMORY_BYTES: u64 = 96 * 1024 * 1024;
pub const RUN_STATE_BYTES: u64 = 64 * 1024;
pub const RUN_LOG_LINES: u64 = 200;

/// A run that never reaches a progress tick is killed after this long.
pub const JOB_DEADLINE_SECS: u64 = 30 * 60;

/// `POST /api/backtest/jobs` takes a year of steps as one JSON document, so
/// this route, and only this route, raises axum's 2 MB body limit.
pub const BODY_LIMIT: usize = 64 * 1024 * 1024;

/// Why a job never entered the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The data does not fit the box's memory cap.
    TooBig { bytes: usize, cap: usize },
    /// A config without steps would run nothing; that is a bad request.
    NoSteps,
    /// The queue is full; a caller retrying must not push the box over RAM.
    QueueFull,
}

impl Refused {
    /// The HTTP answer for a refused submit: a body the box cannot hold is
    /// 413, a config that would run nothing is 400.
    pub fn api_error(&self) -> ApiError {
        match self {
            Refused::TooBig { .. } => ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "job_too_large",
                self.to_string(),
            ),
            Refused::NoSteps => {
                ApiError::new(StatusCode::BAD_REQUEST, "no_steps", self.to_string())
            }
            Refused::QueueFull => ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "queue_full",
                self.to_string(),
            ),
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::TooBig { bytes, cap } => {
                write!(f, "job needs {bytes} bytes, the memory cap is {cap}")
            }
            Refused::NoSteps => write!(f, "the config has no steps"),
            Refused::QueueFull => write!(f, "the queue holds {MAX_QUEUE} jobs already"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl State {
    fn finished(self) -> bool {
        matches!(self, State::Done | State::Failed | State::Cancelled)
    }
}

/// What a caller submits. `config` is the strategy engine's own JSON, so the
/// browser and the box post the same document.
#[derive(Debug, Clone, Deserialize)]
pub struct JobRequest {
    pub source: String,
    pub config: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub id: String,
    pub state: State,
    pub done: u32,
    pub total: u32,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    /// The strategy report, once the job finished.
    pub report: Option<Value>,
    /// The experiment record's id (56.8), when one was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Why the record was not written, when the recorder failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_error: Option<String>,
}

#[cfg(test)]
type ProgressHook = Box<dyn Fn(u32, u32) + Send>;

/// The shared flag and counter a running evaluation reads.
#[derive(Default)]
pub struct Signals {
    done: AtomicU32,
    total: AtomicU32,
    cancel: AtomicBool,
    /// Test hook: pause a run at a progress tick until the test cancels it.
    #[cfg(test)]
    progress_hook: Mutex<Option<ProgressHook>>,
}

impl Signals {
    pub fn done(&self) -> u32 {
        self.done.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn tick(&self, done: u32, total: u32) {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        #[cfg(test)]
        if let Some(hook) = self
            .progress_hook
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
        {
            hook(done, total);
        }
    }
}

type TakenJob = (String, Option<i64>, JobRequest, Arc<Signals>, u32);

struct Job {
    id: String,
    /// 69.3: whose run this is; jobs are listed and fetched per user.
    user_id: Option<i64>,
    request: JobRequest,
    state: State,
    total: u32,
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    error: Option<String>,
    report: Option<Value>,
    run: Option<String>,
    record_error: Option<String>,
    signals: Arc<Signals>,
}

impl Job {
    fn brief(&self) -> Value {
        json!({
            "id": self.id,
            "state": self.state,
            "done": self.signals.done(),
            "total": self.total,
            "createdAt": self.created_at,
            "startedAt": self.started_at,
            "finishedAt": self.finished_at,
            "error": self.error,
        })
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            id: self.id.clone(),
            state: self.state,
            done: self.signals.done(),
            total: self.total,
            created_at: self.created_at,
            started_at: self.started_at,
            finished_at: self.finished_at,
            error: self.error.clone(),
            report: self.report.clone(),
            run: self.run.clone(),
            record_error: self.record_error.clone(),
        }
    }
}

#[derive(Default)]
struct Inner {
    jobs: Vec<Job>,
    running: Option<String>,
}

/// Called once per finished, non-cancelled run: the experiment record (56.8).
pub type Recorder =
    Arc<dyn Fn(Option<i64>, &JobRequest, &Value) -> Result<String, String> + Send + Sync>;

/// How long a cancelled run may keep its worker before the runtime is killed.
/// The host polls the flag every [`PROGRESS_EVERY`] steps, so a healthy loop
/// returns a partial report in milliseconds; this grace is only for a step that
/// never yields and cannot return one.
const CANCEL_GRACE_SECS: i64 = 2;

/// The queue: one running job, the rest in submit order.
pub struct Service {
    inner: Mutex<Inner>,
    cap: usize,
    cache: IndicatorCache,
    recorder: Option<Recorder>,
}

/// `OCD_BACKTEST_MEMORY_MB` or the 192 MB default. Read at call time, like
/// every other setting here, so a test can stub it.
pub fn memory_cap_from_env() -> usize {
    std::env::var("OCD_BACKTEST_MEMORY_MB")
        .ok()
        .and_then(|mb| mb.trim().parse::<usize>().ok())
        .filter(|mb| *mb > 0)
        .map(|mb| mb * 1024 * 1024)
        .unwrap_or(DEFAULT_MEMORY_CAP)
}

impl Default for Service {
    fn default() -> Self {
        Service::new(DEFAULT_MEMORY_CAP)
    }
}

impl Service {
    pub fn new(cap: usize) -> Self {
        Service {
            inner: Mutex::new(Inner::default()),
            cap,
            cache: IndicatorCache::default(),
            recorder: None,
        }
    }

    /// Installs the writer of 56.8; a test that only checks the engine runs
    /// without one.
    pub fn with_recorder(mut self, recorder: Recorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Refuses before anything is queued, so a refused job never occupies the
    /// single running slot.
    pub fn submit(&self, request: JobRequest, user_id: Option<i64>) -> Result<String, Refused> {
        let steps = request.config["steps"]
            .as_array()
            .map(|steps| steps.len())
            .unwrap_or(0);
        let bytes = steps * BYTES_PER_STEP
            + request.source.len()
            + serde_json::to_string(&request.config)
                .map(|json| json.len())
                .unwrap_or(0);
        if steps == 0 {
            return Err(Refused::NoSteps);
        }
        // Capacity check, id choice and push share one lock: two concurrent
        // submits cannot both see the last slot and exceed MAX_QUEUE.
        let mut inner = self.lock();
        if inner
            .jobs
            .iter()
            .filter(|job| !job.state.finished())
            .count()
            >= MAX_QUEUE
        {
            return Err(Refused::QueueFull);
        }
        if bytes > self.cap {
            return Err(Refused::TooBig {
                bytes,
                cap: self.cap,
            });
        }
        let id = format!("bt{}", crate::now_seconds());
        let id = unique_id(&inner, id);
        inner.jobs.push(Job {
            id: id.clone(),
            user_id,
            request,
            state: State::Queued,
            total: steps as u32,
            created_at: crate::now_seconds(),
            started_at: None,
            finished_at: None,
            error: None,
            report: None,
            run: None,
            record_error: None,
            signals: Arc::new(Signals::default()),
        });
        Ok(id)
    }

    /// Every job, oldest first, without reports: a list of ten year-long runs
    /// would otherwise clone gigabytes per request. `get` carries the report.
    pub fn list(&self, user_id: Option<i64>) -> Vec<Value> {
        self.lock()
            .jobs
            .iter()
            .filter(|job| job.user_id == user_id)
            .map(Job::brief)
            .collect()
    }

    pub fn get(&self, id: &str, user_id: Option<i64>) -> Option<Snapshot> {
        self.lock()
            .jobs
            .iter()
            .find(|job| job.id == id && job.user_id == user_id)
            .map(Job::snapshot)
    }

    /// Cancels a queued job outright and flags a running one; a finished job
    /// is left alone and reported as unchanged.
    pub fn cancel(&self, id: &str, user_id: Option<i64>) -> Option<Snapshot> {
        let mut inner = self.lock();
        let running = inner.running.clone();
        let job = inner
            .jobs
            .iter_mut()
            .find(|job| job.id == id && job.user_id == user_id)?;
        match job.state {
            State::Queued => {
                job.state = State::Cancelled;
                job.finished_at = Some(crate::now_seconds());
                job.error = Some("cancelled before it started".into());
            }
            State::Running if running.as_deref() == Some(id) => job.signals.cancel(),
            _ => {}
        }
        Some(job.snapshot())
    }

    /// Marks the next queued job running and hands out its work. At most one
    /// job is ever out, which is what keeps the memory cap meaningful.
    fn take(&self) -> Option<TakenJob> {
        let mut inner = self.lock();
        if inner.running.is_some() {
            return None;
        }
        let job = inner
            .jobs
            .iter_mut()
            .find(|job| job.state == State::Queued)?;
        job.state = State::Running;
        job.started_at = Some(crate::now_seconds());
        let taken = (
            job.id.clone(),
            job.user_id,
            job.request.clone(),
            job.signals.clone(),
            job.total,
        );
        inner.running = Some(taken.0.clone());
        Some(taken)
    }

    fn finish(
        &self,
        id: &str,
        result: Result<(Value, bool), String>,
        recorded: Option<Result<String, String>>,
    ) {
        let mut inner = self.lock();
        inner.running = None;
        let Some(job) = inner.jobs.iter_mut().find(|job| job.id == id) else {
            return;
        };
        job.finished_at = Some(crate::now_seconds());
        match recorded {
            Some(Ok(run)) => job.run = Some(run),
            Some(Err(error)) => job.record_error = Some(error),
            None => {}
        }
        match result {
            Ok((report, cancelled)) => {
                job.state = if cancelled {
                    State::Cancelled
                } else {
                    State::Done
                };
                job.report = Some(report);
            }
            Err(error) => {
                job.state = State::Failed;
                job.error = Some(error);
            }
        }
        // A finished job is never taken again: its request and config can be
        // large (steps, source), so release them and keep only the snapshot.
        job.request = JobRequest {
            source: String::new(),
            config: Value::Null,
        };
        // Retention: a finished job keeps its report until KEEP newer ones
        // exist, so `GET` after a sweep stays bounded.
        let finished: Vec<usize> = inner
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| job.state.finished())
            .map(|(index, _)| index)
            .collect();
        if finished.len() > KEEP {
            for index in finished.iter().take(finished.len() - KEEP).rev() {
                inner.jobs.remove(*index);
            }
        }
    }

    /// Never panics on a poisoned lock: a strategy that panicked must not turn
    /// the next HTTP request into a second panic.
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Runs every queued job in this thread, one at a time. The worker calls
    /// this; a test calls it too, so cancel and progress are tested without a
    /// tokio timer deciding when something happened.
    pub fn run_pending(&self) {
        while let Some((id, user_id, mut request, signals, total)) = self.take() {
            // The accelerators are the engine's own path: a requested
            // indicator is computed once per (source, params, symbol, range)
            // and handed to the host as a column. An id with no fixture case
            // falls through to the strategy's own `c.ta`, which is why this is
            // an error only when the strategy reads it.
            // The record keeps the descriptor the client posted, not the
            // computed columns `prefill_indicators` swaps in: a re-run must
            // take the same path, and a year of columns is not a record.
            let requested = request.config.get("indicators").cloned();
            let cache_ptr = &self.cache;
            let cap = self.cap;
            // The prefill is inside the guard too: a panic in a malformed
            // `config.indicators` must not wedge the single worker slot.
            let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.prefill_indicators(&mut request);
                evaluate(&request, total, signals.clone(), cache_ptr, cap)
            }))
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
                    .unwrap_or_else(|| "strategy host panicked".to_string());
                Err(format!("panic: {message}"))
            });
            let mut recorded = None;
            if let Ok((report, false)) = &mut result {
                if let Some(requested) = requested {
                    request.config["indicators"] = requested;
                }
                // The recorder shells out to git; a panic in it must not
                // wedge the single worker slot, so it is guarded too.
                recorded = self.recorder.as_ref().map(|recorder| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        recorder(user_id, &request, report)
                    }))
                    .unwrap_or_else(|panic| {
                        Err(format!(
                            "the recorder panicked: {}",
                            panic
                                .downcast_ref::<&str>()
                                .copied()
                                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                                .unwrap_or("unknown")
                        ))
                    })
                });
            }
            // Internal hash metadata belongs in run.json, not in the public
            // strategy report of 56.5/56.9 (including cancelled runs).
            if let Ok((report, _)) = &mut result {
                if let Some(object) = report.as_object_mut() {
                    object.remove("_sourceHash");
                    object.remove("_strippedHash");
                }
            }
            self.finish(&id, result, recorded);
        }
    }

    /// Fills `config.indicators` from the accelerators, through the cache.
    fn prefill_indicators(&self, request: &mut JobRequest) {
        let Some(requested) = request.config["indicators"].as_array() else {
            return;
        };
        let bars: Vec<oc_core::stats::Bar> = request.config["steps"]
            .as_array()
            .map(|steps| steps.iter().map(step_bar).collect())
            .unwrap_or_default();
        let (from, to) = match (bars.first(), bars.last()) {
            (Some(first), Some(last)) => (first.time, last.time + 1),
            _ => return,
        };
        let symbol = request.config["symbol"].as_str().unwrap_or("").to_owned();
        // The cache key's "source" is the bar data itself: two jobs over the
        // same symbol and time range can carry different prices.
        let input = crate::experiments::sha256_hex(
            &serde_json::to_vec(&request.config["steps"]).unwrap_or_default(),
        );
        let mut columns = serde_json::Map::new();
        for entry in requested {
            let Some(id) = entry["id"].as_str() else {
                continue;
            };
            let Some(kind) = oc_core::indicators::accelerator(id) else {
                continue;
            };
            let raw_params = entry.get("params").cloned().unwrap_or_default();
            let params = indicator_params(&raw_params);
            // The cached thing is the indicator's output over one data set, so
            // the key includes the indicator and the input bars, not the
            // strategy text.
            let key = IndicatorCache::key(
                &format!("{id}:{input}"),
                &raw_params.to_string(),
                &symbol,
                from,
                to,
            );
            let series = self.cache.get_or_compute(key, || {
                let columns = oc_core::indicators::compute(kind, &bars, params);
                kind.outputs()
                    .iter()
                    .zip(columns)
                    .map(|(name, values)| CachedSeries {
                        name: (*name).to_owned(),
                        values,
                    })
                    .collect()
            });
            // A single-output accelerator is the common case; a multi-output
            // one is stored under `ID:SERIES`.
            for cached in series.iter() {
                let name = if kind.outputs().len() == 1 {
                    id.to_owned()
                } else {
                    format!("{id}:{}", cached.name)
                };
                columns.insert(
                    name,
                    Value::Array(
                        cached
                            .values
                            .iter()
                            .map(|value| {
                                if value.is_finite() {
                                    json!(value)
                                } else {
                                    Value::Null
                                }
                            })
                            .collect(),
                    ),
                );
            }
        }
        request.config["indicators"] = Value::Object(columns);
    }
}

/// A step object as the accelerator reads it.
fn step_bar(step: &Value) -> oc_core::stats::Bar {
    oc_core::stats::Bar {
        time: step["time"].as_i64().unwrap_or_default(),
        open: step["open"].as_f64().unwrap_or(0.0),
        high: step["high"].as_f64().unwrap_or(0.0),
        low: step["low"].as_f64().unwrap_or(0.0),
        close: step["close"].as_f64().unwrap_or(0.0),
        volume: step["volume"].as_f64().unwrap_or(0.0),
    }
}

/// The accelerator's params, which are the indicator's own settings.
fn indicator_params(raw: &Value) -> oc_core::indicators::Params {
    let mut params = oc_core::indicators::Params::default();
    if let Some(value) = raw["period"].as_u64() {
        params.period = value as usize;
    }
    if let Some(value) = raw["fast"].as_u64() {
        params.fast = value as usize;
    }
    if let Some(value) = raw["slow"].as_u64() {
        params.slow = value as usize;
    }
    if let Some(value) = raw["signal"].as_u64() {
        params.signal = value as usize;
    }
    if let Some(value) = raw["k"].as_u64() {
        params.k = value as usize;
    }
    if let Some(value) = raw["d"].as_u64() {
        params.d = value as usize;
    }
    if let Some(value) = raw["stdDev"].as_f64() {
        params.std_dev = value;
    }
    params
}

fn unique_id(inner: &Inner, base: String) -> String {
    if !inner.jobs.iter().any(|job| job.id == base) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}-{n}");
        if !inner.jobs.iter().any(|job| job.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Evaluates one job through the browser bundle. A refusal to compile or a
/// thrown host error is the job's error; a host report with `ok:false` is not.
pub fn evaluate(
    request: &JobRequest,
    total: u32,
    signals: Arc<Signals>,
    cache: &IndicatorCache,
    cap: usize,
) -> Result<(Value, bool), String> {
    use rquickjs::{CatchResultExt, Context, Function, Runtime};

    let _ = cache;
    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    // The heap limit is the queue's own cap, so raising
    // `OCD_BACKTEST_MEMORY_MB` raises both and there is one policy, not two.
    runtime.set_memory_limit(cap);
    // A loop that never calls the context back cannot be stopped by the host's
    // fuel counter or by the progress tick; QuickJS's interrupt handler can.
    // A cancel first gets a grace period: the host's own poll returns the
    // partial report, and only a step that never yields is killed.
    let watchdog = signals.clone();
    let deadline = crate::now_seconds() + JOB_DEADLINE_SECS as i64;
    let cancel_at = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let watch_at = cancel_at.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        let now = crate::now_seconds();
        if now > deadline {
            return true;
        }
        if !watchdog.cancel.load(Ordering::Relaxed) {
            return false;
        }
        let first = watch_at.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        let since = if first.is_ok() {
            now
        } else {
            watch_at.load(Ordering::Relaxed)
        };
        now - since >= CANCEL_GRACE_SECS
    })));
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    // The box owns a run's ceilings: a posted config cannot raise them.
    let mut config = request.config.clone();
    config["memoryBytes"] = json!(RUN_MEMORY_BYTES);
    config["stateBytes"] = json!(RUN_STATE_BYTES);
    config["maxLogLines"] = json!(RUN_LOG_LINES);
    config["progress"] = json!({ "every": PROGRESS_EVERY });
    let config = serde_json::to_string(&config).map_err(|error| error.to_string())?;

    context.with(|ctx| {
        ctx.eval::<(), _>(HOST_BUNDLE)
            .catch(&ctx)
            .map_err(|error| format!("{error:?}"))?;
        let host: rquickjs::Object = ctx
            .globals()
            .get("__strategyHost")
            .map_err(|error| format!("{error:?}"))?;
        let strip: Function = host.get("strip").map_err(|error| format!("{error:?}"))?;
        let stripped = strip
            .call::<_, String>((request.source.as_str(),))
            .catch(&ctx)
            .ok();
        let run: Function = host.get("run").map_err(|error| format!("{error:?}"))?;

        let progress = signals.clone();
        let on_step = Function::new(ctx.clone(), move |done: u32, reported_total: u32| {
            progress.tick(done, reported_total.max(total).max(1));
        })
        .map_err(|error| format!("{error:?}"))?;
        let cancelled = signals.clone();
        let on_cancel = Function::new(ctx.clone(), move || {
            cancelled.cancel.load(Ordering::Relaxed)
        })
        .map_err(|error| format!("{error:?}"))?;

        let report: String = run
            .call((request.source.as_str(), config.as_str(), on_step, on_cancel))
            .catch(&ctx)
            .map_err(|error| format!("{error:?}"))?;
        let mut report: Value = serde_json::from_str(&report)
            .map_err(|error| format!("report is not JSON: {error}"))?;
        // 56.5b: hand the recorder both fingerprints without widening the
        // public strategy report; `run_pending` removes these keys.
        if let (Some(stripped), Some(object)) = (stripped, report.as_object_mut()) {
            object.insert(
                "_sourceHash".into(),
                json!(crate::experiments::sha256_hex(request.source.as_bytes())),
            );
            object.insert(
                "_strippedHash".into(),
                json!(crate::experiments::sha256_hex(stripped.as_bytes())),
            );
        }
        // The report is the source of truth for a cancel: a flag that flipped
        // after the last step did not cancel anything.
        let cancelled = report["cancelled"].as_bool().unwrap_or(false);
        Ok::<_, String>((report, cancelled))
    })
}

/// Spawns the single worker thread a live server needs.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            // A run is CPU-bound QuickJS, so it must not sit on an async
            // worker: one blocking thread per pass, then the queue again.
            let pass = state.clone();
            let _ = tokio::task::spawn_blocking(move || pass.backtest().run_pending()).await;
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    });
}

/// `POST /api/backtest/jobs`: queue a run. A job that cannot fit the box is
/// refused here, before it takes the single running slot.
async fn handler_user(
    state: &AppState,
    auth: Option<&crate::auth::AuthInfo>,
) -> Result<Option<i64>, ApiError> {
    Ok(Some(crate::auth::acting_user(state, auth).await?))
}

pub async fn submit(
    AxumState(state): AxumState<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    Json(request): Json<JobRequest>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    let id = state
        .backtest()
        .submit(request, user_id)
        .map_err(|refused| refused.api_error())?;
    Ok(Json(json!({ "id": id })))
}

/// `GET /api/backtest/jobs`: every job, oldest first, finished reports included.
pub async fn list(
    AxumState(state): AxumState<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    Ok(Json(json!({ "jobs": state.backtest().list(user_id) })))
}

/// `GET /api/backtest/jobs/{id}`: one job's state and, when it is finished,
/// its strategy report.
pub async fn get(
    AxumState(state): AxumState<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    state
        .backtest()
        .get(&id, user_id)
        .map(|job| Json(json!(job)))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_job", "unknown job"))
}

/// `DELETE /api/backtest/jobs/{id}`: drop a queued job, or stop a running one
/// at its next progress tick.
pub async fn cancel(
    AxumState(state): AxumState<AppState>,
    auth: Option<axum::Extension<crate::auth::AuthInfo>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let user_id = handler_user(&state, auth.as_ref().map(|axum::Extension(info)| info)).await?;
    state
        .backtest()
        .cancel(&id, user_id)
        .map(|job| Json(json!(job)))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_job", "unknown job"))
}

/// One cached indicator series.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedSeries {
    pub name: String,
    pub values: Vec<f64>,
}

/**
 * The indicator cache: (source hash, params, symbol, range) → series.
 *
 * A sweep reuses the bands it already computed, and a hit is a clone of the
 * `Arc`, not a recompute. The caller owns the compute closure, so this stays
 * the same for JS and for an accelerator.
 */
/// Bounded shared cache: each entry can hold a whole series, so unbounded
/// growth across different jobs is a memory leak. Oldest inserted keys leave
/// first once the limit is reached.
const MAX_CACHED_INDICATORS: usize = 32;

#[derive(Default)]
struct CacheInner {
    entries: HashMap<String, Arc<Vec<CachedSeries>>>,
    order: VecDeque<String>,
}

#[derive(Default)]
pub struct IndicatorCache {
    entries: Mutex<CacheInner>,
    computed: AtomicU32,
}

impl IndicatorCache {
    pub fn key(source: &str, params: &str, symbol: &str, from: i64, to: i64) -> String {
        let mut hasher = Sha256::new();
        hasher.update(source.as_bytes());
        let hash: String = hasher
            .finalize()
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{hash}|{params}|{symbol}|{from}|{to}")
    }

    pub fn get(&self, key: &str) -> Option<Arc<Vec<CachedSeries>>> {
        self.entries
            .lock()
            .expect("indicator cache lock")
            .entries
            .get(key)
            .cloned()
    }

    pub fn get_or_compute(
        &self,
        key: String,
        compute: impl FnOnce() -> Vec<CachedSeries>,
    ) -> Arc<Vec<CachedSeries>> {
        if let Some(hit) = self.get(&key) {
            return hit;
        }
        let value = Arc::new(compute());
        self.computed.fetch_add(1, Ordering::Relaxed);
        let mut inner = self.entries.lock().expect("indicator cache lock");
        if let Some(hit) = inner.entries.get(&key) {
            return hit.clone();
        }
        while inner.entries.len() >= MAX_CACHED_INDICATORS {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            inner.entries.remove(&oldest);
        }
        inner.order.push_back(key.clone());
        inner.entries.insert(key, value.clone());
        value
    }

    /// How many closures actually ran, for the tests and the report.
    pub fn computed(&self) -> u32 {
        self.computed.load(Ordering::Relaxed)
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .expect("indicator cache lock")
            .entries
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn request(count: usize, source: &str) -> JobRequest {
        JobRequest {
            source: source.to_owned(),
            config: json!({
                "symbol": "EURUSD",
                "stepSeconds": 60,
                "anchor": "calendar_day",
                "steps": steps(count),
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
            }),
        }
    }

    const OPEN_ONCE: &str = r#"strategy({ id: "t", name: "t",
        onStep(c) { if (!c.state.done) { c.state.done = true;
            c.order({ side: "long", type: "market", size: 0.1 }); } } });"#;

    #[test]
    fn a_job_over_the_memory_cap_is_refused_before_it_is_queued() {
        let service = Service::new(1_000_000);
        assert!(matches!(
            service.submit(request(10_000, "strategy({ id: 'x', name: 'x' });"), None),
            Err(Refused::TooBig { .. })
        ));
        assert!(
            service.list(None).is_empty(),
            "nothing may occupy the queue"
        );
    }

    #[test]
    fn a_config_without_steps_is_refused() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        assert!(service
            .submit(request(0, "strategy({ id: 'x', name: 'x' });"), None)
            .is_err());
    }

    #[test]
    fn one_job_runs_and_the_rest_wait_their_turn() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        service.submit(request(5, OPEN_ONCE), None).unwrap();
        service.submit(request(5, OPEN_ONCE), None).unwrap();
        let (id, _, _, _, _) = service.take().expect("first job");
        assert!(service.take().is_none(), "one running job, the rest queued");
        assert_eq!(service.get(&id, None).unwrap().state, State::Running);
        service.finish(&id, Ok((json!({ "ok": true }), false)), None);
        let (second, _, _, _, _) = service.take().expect("second job");
        assert_ne!(second, id);
    }

    #[test]
    fn cancelling_a_queued_job_never_starts_it() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        service.submit(request(5, OPEN_ONCE), None).unwrap();
        let queued = service.submit(request(5, OPEN_ONCE), None).unwrap();
        let snapshot = service.cancel(&queued, None).unwrap();
        assert_eq!(snapshot.state, State::Cancelled);
        assert!(service.take().is_some(), "the first job still runs");
        assert!(service.take().is_none(), "the cancelled job does not");
    }

    #[test]
    fn the_browser_host_runs_and_reports_a_fill() {
        let job = request(4, OPEN_ONCE);
        let (report, cancelled) = evaluate(
            &job,
            4,
            Arc::new(Signals::default()),
            &IndicatorCache::default(),
            DEFAULT_MEMORY_CAP,
        )
        .expect("host run");
        assert!(!cancelled);
        assert_eq!(report["ok"], json!(true), "{}", report["error"]);
        assert_eq!(report["fills"][0]["time"], json!(1_700_000_100i64));
        assert_eq!(report["fills"][0]["lots"], json!(0.1));
    }

    /// 56.13: `docs/design/STRATEGY_API.md` test 10. The fixture is the one
    /// `src/__tests__/strategy-host-parity.test.ts` runs through the browser's
    /// own `runStrategy`; both hosts must agree with it, so a change to either
    /// side of the seam fails here or there.
    #[test]
    fn the_server_host_agrees_with_the_parity_fixture() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../fixtures/strategy-parity.json"))
                .expect("fixture");
        let job = JobRequest {
            source: fixture["source"].as_str().expect("source").to_owned(),
            config: fixture["config"].clone(),
        };
        let total = fixture["config"]["steps"].as_array().expect("steps").len() as u32;
        let (report, cancelled) = evaluate(
            &job,
            total,
            Arc::new(Signals::default()),
            &IndicatorCache::default(),
            DEFAULT_MEMORY_CAP,
        )
        .expect("host run");
        assert!(!cancelled);
        assert_eq!(report["ok"], json!(true), "{}", report["error"]);
        assert_eq!(report["fills"], fixture["expected"]["fills"]);
        assert_eq!(report["refusals"], fixture["expected"]["refusals"]);
        assert_eq!(
            report["account"]["positions"],
            fixture["expected"]["positions"]
        );
    }

    #[test]
    fn a_cancel_lands_inside_the_run_and_keeps_the_report() {
        let job = request(20_000, OPEN_ONCE);
        let signals = Arc::new(Signals::default());
        // Pause the run at the first progress tick after the start, then
        // cancel: the host must stop inside the run, without a scheduling race.
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        let paused = Arc::new(AtomicBool::new(false));
        {
            let mut hook = signals
                .progress_hook
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let paused = paused.clone();
            *hook = Some(Box::new(move |done, _| {
                // The host reports the final count once more after cancelling,
                // so pause on the first tick at the boundary only.
                if done == PROGRESS_EVERY && !paused.swap(true, Ordering::Relaxed) {
                    seen_tx.send(()).expect("test is waiting");
                    go_rx.recv().expect("test releases the run");
                }
            }));
        }
        let worker = {
            let signals = signals.clone();
            std::thread::spawn(move || {
                evaluate(
                    &job,
                    20_000,
                    signals,
                    &IndicatorCache::default(),
                    DEFAULT_MEMORY_CAP,
                )
            })
        };
        seen_rx.recv().expect("the run reached a progress tick");
        assert_eq!(signals.done(), PROGRESS_EVERY, "the run is mid-flight");
        signals.cancel();
        go_tx.send(()).expect("the run is waiting");
        let (report, cancelled) = worker.join().expect("worker").expect("host run");
        assert!(cancelled);
        assert_eq!(report["cancelled"], json!(true));
        assert_eq!(
            report["ok"],
            json!(false),
            "a partial run is not a complete one"
        );
        assert!(
            (signals.done() as usize) < 20_000,
            "cancel must stop before the last step, not after"
        );
        assert_eq!(
            signals.done(),
            PROGRESS_EVERY,
            "cancel stops at the progress tick, not after more steps"
        );
        assert!(
            signals.done() > 0,
            "the cancel landed inside the run, not before it"
        );
        assert_eq!(report["fills"][0]["lots"], json!(0.1), "the report is kept");
    }

    #[test]
    fn a_cancelled_job_report_drops_internal_hash_metadata() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        let id = service.submit(request(4, OPEN_ONCE), Some(7)).unwrap();
        let signals = {
            let inner = service.lock();
            inner
                .jobs
                .iter()
                .find(|job| job.id == id)
                .expect("job")
                .signals
                .clone()
        };
        let cancel = signals.clone();
        {
            let mut hook = signals
                .progress_hook
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            *hook = Some(Box::new(move |_, _| cancel.cancel()));
        }
        service.run_pending();
        let snapshot = service.get(&id, Some(7)).expect("job");
        assert_eq!(snapshot.state, State::Cancelled);
        let report = snapshot.report.expect("cancelled report");
        assert_eq!(report["cancelled"], json!(true));
        assert!(report.get("_sourceHash").is_none(), "{report}");
        assert!(report.get("_strippedHash").is_none(), "{report}");
    }

    #[test]
    fn a_busy_step_is_interrupted_after_the_cancel_grace() {
        // The strategy's top level never yields, so the host's own cancel poll
        // is never reached: only the runtime's interrupt handler can stop it.
        // (A loop inside `onStep` is racy: if the cancel lands first, the host
        // returns its partial report, which is correct but not this path.)
        let spinning = "for (;;) {}";
        let job = request(10, spinning);
        let signals = Arc::new(Signals::default());
        let watcher = {
            let signals = signals.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                signals.cancel();
            })
        };
        let started = std::time::Instant::now();
        let outcome = evaluate(
            &job,
            10,
            signals.clone(),
            &IndicatorCache::default(),
            DEFAULT_MEMORY_CAP,
        );
        watcher.join().unwrap();
        assert!(outcome.is_err(), "a killed runtime has no partial report");
        assert!(
            started.elapsed() >= std::time::Duration::from_secs(1),
            "the grace lets a healthy loop return its own partial report first"
        );
    }

    /// The numbers 56.7 asks for. Ignored by default because it is a
    /// measurement, not a gate:
    ///
    ///   cargo test -p ocd --lib full_year -- --ignored --nocapture
    #[test]
    #[ignore = "measurement: prints the 56.7 numbers"]
    fn full_year_pass_numbers() {
        use std::time::Instant;

        let count = 370_000usize; // a year of M1
        let bars: Vec<oc_core::stats::Bar> = (0..count)
            .map(|i| {
                let close = 1.1 + ((i as f64) * 0.618).sin() * 0.002;
                oc_core::stats::Bar {
                    time: 1_700_000_040 + (i as i64) * 60,
                    open: close,
                    high: close + 0.0004,
                    low: close - 0.0004,
                    close,
                    volume: 1.0,
                }
            })
            .collect();

        let peak = || {
            std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|status| {
                    status
                        .lines()
                        .find(|line| line.starts_with("VmHWM:"))
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|kb| kb.parse::<f64>().ok())
                })
                .map(|kb| kb / 1024.0)
                .unwrap_or(0.0)
        };
        let before = peak();

        let start = Instant::now();
        let mut values = 0usize;
        for kind in oc_core::indicators::accelerated() {
            let columns = oc_core::indicators::compute(*kind, &bars, Default::default());
            values += columns.iter().map(|column| column.len()).sum::<usize>();
        }
        let rust = start.elapsed().as_secs_f64();

        // The same SMA(20) end to end, twice: once as the strategy computes it
        // in `c.ta` (the JS path), once from the accelerator column the runner
        // hands the host. Only the indicator's source differs between the two
        // runs, so the seconds are comparable.
        let js_source = r#"let sma;
               strategy({ id: "m", name: "m",
                init(c) { sma = c.ta.sma(c.series("close"), 20); },
                onStep(c) {},
                onEnd(c) { c.log(String(sma.at(0))); } });"#;
        let rust_source = r#"strategy({ id: "m", name: "m",
                onStep(c) { c.state.n = (c.state.n || 0) + 1;
                            if (c.state.n === 370000) c.log(String(c.indicator("SMA"))); } });"#;

        // Through the queue, so the accelerated run really takes the engine's
        // path (prefill through the cache) and not the bypass.
        let service = Service::new(768 * 1024 * 1024);
        let run = |mut job: JobRequest, accelerated: bool| {
            // A pass raises the browser's per-step CPU budget: one GC pause can
            // be tens of ms. The box's own ceilings are applied by `evaluate`.
            job.config["stepBudgetMs"] = json!(1000);
            if accelerated {
                job.config["indicators"] = json!([{ "id": "SMA", "params": { "period": 20 } }]);
            }
            let start = Instant::now();
            let id = service.submit(job, None).expect("fits the measurement cap");
            service.run_pending();
            let elapsed = start.elapsed().as_secs_f64();
            let snapshot = service.get(&id, None).expect("job");
            assert_eq!(snapshot.state, State::Done, "{:?}", snapshot.error);
            let report = snapshot.report.expect("report");
            assert_eq!(report["ok"], json!(true), "{}", report["error"]);
            let last: f64 = report["logs"][0].as_str().unwrap().parse().unwrap();
            (elapsed, last)
        };

        let (js, js_last) = run(request(count, js_source), false);
        let (accelerated, accelerated_last) = run(request(count, rust_source), true);
        assert!(
            (js_last - accelerated_last).abs() < 1e-9,
            "the two paths must agree: {js_last} vs {accelerated_last}"
        );

        println!(
            "steps={count} rust_all_eight={rust:.3}s values={values} \
             js_ta_sma20={js:.3}s accelerated_sma20={accelerated:.3}s \
             same_value={js_last} peak_rss={:.0}MB (before {before:.0}MB)",
            peak()
        );
    }

    #[test]
    fn a_queued_job_runs_end_to_end_with_progress() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        let id = service.submit(request(7, OPEN_ONCE), None).unwrap();
        assert_eq!(service.get(&id, None).unwrap().state, State::Queued);
        service.run_pending();
        let done = service.get(&id, None).unwrap();
        assert_eq!(done.state, State::Done);
        assert_eq!((done.done, done.total), (7, 7), "progress covers the run");
        assert_eq!(done.report.unwrap()["fills"][0]["lots"], json!(0.1));
        assert!(!service.list(None).is_empty());
        // The list is the cheap view: no report to clone per request.
        assert!(service.list(None)[0].get("report").is_none());
    }

    #[test]
    fn a_requested_indicator_comes_from_the_accelerator_and_the_cache() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        let mut first = request(
            40,
            r#"strategy({ id: "i", name: "i",
                 onStep(c) { c.state.n = (c.state.n || 0) + 1;
                             if (c.state.n === 40) c.log(String(c.indicator("SMA"))); } });"#,
        );
        first.config["indicators"] = json!([{ "id": "SMA", "params": { "period": 5 } }]);
        let id = service.submit(first, None).unwrap();
        service.run_pending();
        let report = service.get(&id, None).unwrap().report.expect("report");
        assert_eq!(report["ok"], json!(true), "{}", report["error"]);
        let value: f64 = report["logs"][0].as_str().unwrap().parse().unwrap();
        let bars: Vec<oc_core::stats::Bar> = request(40, "").config["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(step_bar)
            .collect();
        let expected = oc_core::indicators::compute(
            oc_core::indicators::Indicator::Sma,
            &bars,
            oc_core::indicators::Params {
                period: 5,
                ..Default::default()
            },
        );
        let expected = *expected[0].last().unwrap();
        assert!((value - expected).abs() < 1e-9, "{value} vs {expected}");
        assert_eq!(service.cache.len(), 1);

        // A second job over the same bars and params is a cache hit.
        let mut second = request(40, r#"strategy({ id: "i", name: "i", onStep(c) {} });"#);
        second.config["indicators"] = json!([{ "id": "SMA", "params": { "period": 5 } }]);
        service.submit(second, None).unwrap();
        service.run_pending();
        assert_eq!(
            service.cache.computed(),
            1,
            "one computation for two jobs: {} keys",
            service.cache.len()
        );
    }

    #[test]
    fn the_indicator_cache_does_not_serve_another_jobs_bars() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        let mut first = request(40, "");
        first.config["indicators"] = json!([{ "id": "SMA", "params": { "period": 5 } }]);
        let mut second = request(40, "");
        for step in second.config["steps"].as_array_mut().unwrap() {
            step["close"] = json!(2.1);
        }
        second.config["indicators"] = json!([{ "id": "SMA", "params": { "period": 5 } }]);
        service.prefill_indicators(&mut first);
        service.prefill_indicators(&mut second);
        let last = |job: &JobRequest| {
            job.config["indicators"]["SMA"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_f64()
                .unwrap()
        };
        assert!((last(&first) - 1.1).abs() < 1e-9);
        assert!(
            (last(&second) - 2.1).abs() < 1e-9,
            "second job got the first job's series: {}",
            last(&second)
        );
        assert_eq!(
            service.cache.computed(),
            2,
            "different bars need a recompute"
        );
    }

    #[test]
    fn a_posted_config_cannot_raise_the_runs_own_ceilings() {
        let job = {
            let mut job = request(
                3,
                r#"strategy({ id: "l", name: "l", onStep(c) {
                     for (let i = 0; i < 400; i += 1) c.log("x");
                   } });"#,
            );
            job.config["maxLogLines"] = json!(1_000_000);
            job.config["memoryBytes"] = json!(1_000_000_000u64);
            job
        };
        let (report, _) = evaluate(
            &job,
            3,
            Arc::new(Signals::default()),
            &IndicatorCache::default(),
            DEFAULT_MEMORY_CAP,
        )
        .expect("host run");
        assert_eq!(
            report["logs"].as_array().unwrap().len(),
            RUN_LOG_LINES as usize,
            "the box caps the log, not the posted config"
        );
    }

    /// The 56.8 promise: a run's record re-runs to the same result hash.
    #[test]
    fn a_recorded_run_reruns_to_the_same_result_hash() {
        let scratch = crate::experiments::scratch();
        let store = crate::experiments::Store::new(&scratch);
        let recorder_store = store.clone();
        let service = Service::new(DEFAULT_MEMORY_CAP).with_recorder(Arc::new(
            move |user_id: Option<i64>, request: &JobRequest, report: &Value| {
                recorder_store.record(user_id, request, report)
            },
        ));

        let id = service.submit(request(40, OPEN_ONCE), Some(7)).unwrap();
        service.run_pending();
        assert_eq!(service.get(&id, Some(7)).unwrap().state, State::Done);
        let runs = store.list(7);
        assert_eq!(runs.len(), 1, "a finished job writes one record");
        let first = runs[0]["resultHash"].as_str().unwrap().to_owned();
        let run_id = runs[0]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            service.get(&id, Some(7)).unwrap().run.as_deref(),
            Some(run_id.as_str()),
            "the job names the record it wrote"
        );

        // The recorded request goes back through the queue unchanged.
        let again = store.rerun(7, &run_id).expect("rerun");
        let second = service.submit(again, Some(7)).unwrap();
        service.run_pending();
        assert_eq!(service.get(&second, Some(7)).unwrap().state, State::Done);
        let runs = store.list(7);
        assert_eq!(runs.len(), 2, "the rerun wrote a second record");
        for run in &runs {
            assert_eq!(run["resultHash"].as_str().unwrap(), first, "same numbers");
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_typescript_run_records_source_and_stripped_hashes() {
        let scratch = crate::experiments::scratch();
        let store = crate::experiments::Store::new(&scratch);
        let recorder_store = store.clone();
        let service = Service::new(DEFAULT_MEMORY_CAP).with_recorder(Arc::new(
            move |user_id: Option<i64>, request: &JobRequest, report: &Value| {
                recorder_store.record(user_id, request, report)
            },
        ));
        let source = r#"strategy({
  id: "ts.record",
  name: "TS record",
  onStep(c: any, step: any) {
    const ignored: number = 1;
  },
});"#;
        let id = service.submit(request(2, source), Some(7)).unwrap();
        service.run_pending();
        let snapshot = service.get(&id, Some(7)).unwrap();
        assert_eq!(snapshot.state, State::Done);
        let report = snapshot.report.expect("report");
        assert!(report.get("_sourceHash").is_none(), "{report}");
        assert!(report.get("_strippedHash").is_none(), "{report}");
        let run_id = snapshot.run.expect("recorded run");
        let run = store.get(7, &run_id).unwrap();
        assert_eq!(
            run["strategy"]["sourceHash"],
            json!(crate::experiments::sha256_hex(source.as_bytes()))
        );
        assert_eq!(
            run["strategy"]["hash"], run["strategy"]["sourceHash"],
            "the old hash field stays the source hash"
        );
        let stripped_hash = run["strategy"]["strippedHash"]
            .as_str()
            .expect("stripped hash")
            .to_owned();
        assert_eq!(stripped_hash.len(), 64, "{run}");
        assert_ne!(stripped_hash, run["strategy"]["sourceHash"], "{run}");
        assert!(
            run["strategy"]["source"]
                .as_str()
                .unwrap()
                .contains("const ignored: number"),
            "the raw TypeScript source is retained"
        );
        let again = store.rerun(7, &run_id).unwrap();
        let second = service.submit(again, Some(7)).unwrap();
        service.run_pending();
        let rerun_id = service.get(&second, Some(7)).unwrap().run.unwrap();
        let rerun = store.get(7, &rerun_id).unwrap();
        assert_eq!(rerun["strategy"]["strippedHash"], json!(stripped_hash));
        assert_eq!(rerun["resultHash"], run["resultHash"]);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[tokio::test]
    async fn a_run_imports_into_the_journal_once_with_its_source_and_run_id() {
        let pool = crate::db::open_memory().await.expect("db");
        let owner_id = crate::users::ensure_owner(&pool, "owner")
            .await
            .expect("owner");
        sqlx::query(
            "INSERT INTO accounts (id, label, platform, mode, created_at, user_id) \
             VALUES ('acc', 'Account', 'paper', 'demo', 1, ?)",
        )
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("account");
        let run = json!({
            "config": {
                "spec": { "tickSize": 0.00001, "contractSize": 100000.0 },
                "costs": { "commissionPerLot": 2.0 },
            },
            "trades": [{
                "symbol": "EURUSD", "side": "long", "lots": 0.5,
                "entry": 1.1, "exit": 1.106, "openedAt": 100, "closedAt": 200,
                "mfe": 0.008, "mae": 0.002,
            }, {
                "symbol": "EURUSD", "side": "long", "lots": 0.0,
                "entry": 1.1, "exit": 1.106, "openedAt": 100, "closedAt": 200,
            }],
        });
        let written = crate::experiments::import(&pool, "run9", "acc", owner_id, &run)
            .await
            .expect("import");
        assert_eq!(written, 1);
        assert_eq!(
            crate::experiments::import(&pool, "run9", "acc", owner_id, &run)
                .await
                .expect("second import"),
            0,
            "re-importing is a no-op"
        );
        let (source, run_id, net, entry, commission, mfe): (String, String, f64, i64, f64, i64) =
            sqlx::query_as("SELECT source, run_id, net, entry_avg, commission, mfe FROM trades")
                .fetch_one(&pool)
                .await
                .expect("row");
        assert_eq!(source, "backtest");
        assert_eq!(run_id, "run9");
        assert_eq!(entry, 110_000);
        // Gross 300; the slice paid the entry deal and the exit deal, each
        // `2.0 × 0.5`, exactly as the port took them off its balance.
        assert!((net - (0.006 * 0.5 * 100_000.0 - 2.0 * 0.5 * 2.0)).abs() < 1e-9);
        assert!(
            (commission + 2.0).abs() < 1e-9,
            "the journal stores both deals as one negative cost"
        );
        assert_eq!(mfe, 800, "MAE/MFE are the schema's integer ticks");
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM trades")
                .fetch_one(&pool)
                .await
                .expect("count"),
            1,
            "a zero-lot slice is not a trade"
        );
    }

    #[test]
    fn finished_jobs_do_not_fill_the_queue_and_the_oldest_prune() {
        let service = Service::new(DEFAULT_MEMORY_CAP);
        for _ in 0..MAX_QUEUE {
            let id = service.submit(request(1, OPEN_ONCE), None).unwrap();
            let (taken, _, _, _, _) = service.take().expect("the job starts");
            assert_eq!(taken, id);
            service.finish(&id, Ok((json!({ "ok": true }), false)), None);
        }
        let id = service
            .submit(request(1, OPEN_ONCE), None)
            .expect("finished jobs are retained history, not queue capacity");
        let (taken, _, _, _, _) = service.take().expect("the new job starts");
        assert_eq!(taken, id);
        service.finish(&id, Ok((json!({ "ok": true }), false)), None);

        for _ in 0..(KEEP + 2) {
            let id = service.submit(request(1, OPEN_ONCE), None).unwrap();
            let (taken, _, _, _, _) = service.take().expect("the job starts");
            assert_eq!(taken, id);
            service.finish(&id, Ok((json!({ "ok": true }), false)), None);
        }
        assert_eq!(
            service.list(None).len(),
            KEEP,
            "only the newest finished jobs stay"
        );
    }

    #[test]
    fn the_indicator_cache_is_bounded_and_evicts_the_oldest_key() {
        let cache = IndicatorCache::default();
        let total = 40u32;
        for index in 0..total {
            let key = IndicatorCache::key("sma", &index.to_string(), "EURUSD", 1, 2);
            cache.get_or_compute(key, || {
                vec![CachedSeries {
                    name: "sma".into(),
                    values: vec![index as f64],
                }]
            });
        }
        assert!(cache.len() <= 32, "cache grew to {} entries", cache.len());
        let oldest = IndicatorCache::key("sma", "0", "EURUSD", 1, 2);
        let newest = IndicatorCache::key("sma", "39", "EURUSD", 1, 2);
        assert!(
            cache.get(&oldest).is_none(),
            "oldest entry should be evicted"
        );
        assert!(cache.get(&newest).is_some(), "newest entry should remain");
    }

    #[test]
    fn the_cache_computes_once_per_key() {
        let cache = IndicatorCache::default();
        let key = IndicatorCache::key("ema", "20", "EURUSD", 1, 2);
        let compute = || {
            vec![CachedSeries {
                name: "ema".into(),
                values: vec![1.0],
            }]
        };
        let first = cache.get_or_compute(key.clone(), compute);
        let second = cache.get_or_compute(key.clone(), compute);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.computed(), 1);
        assert_eq!(cache.len(), 1);
        assert_ne!(
            key,
            IndicatorCache::key("ema", "21", "EURUSD", 1, 2),
            "params are part of the key"
        );
    }
}

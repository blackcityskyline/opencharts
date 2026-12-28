//! 65.3a — background history download jobs on the server.
//!
//! The server runs the same importer as `ocd-cli history import`, one day at a
//! time and one job at a time (the box has 1.6 GB RAM). Each day goes through
//! `history_import::write_day`, so the 65.2 write lock, immutable batch and
//! manifest path stay single-sourced. Data is written per day rather than
//! collected in memory, and a job stops before a day whose planned bytes would
//! cross the configured disk budget.

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use axum::{
    extract::{Path as AxumPath, State as AxumState},
    http::StatusCode,
    Extension, Json,
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    api_tokens::TokenRow,
    auth::{ApiError, AuthInfo},
    history_import::{self, DayPlan, HistorySource, ImportOptions, ImportedDay},
    AppState,
};

pub const DEFAULT_DISK_BUDGET: u64 = 5 * 1024 * 1024 * 1024;
/// Finished job records kept before the oldest are pruned.
pub const KEEP: usize = 50;

/// `OCD_HISTORY_BUDGET_BYTES`, default 5 GiB.
pub fn budget_from_env() -> u64 {
    std::env::var("OCD_HISTORY_BUDGET_BYTES")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|bytes| *bytes > 0)
        .unwrap_or(DEFAULT_DISK_BUDGET)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
    Stopped,
}

impl State {
    fn finished(self) -> bool {
        matches!(
            self,
            State::Done | State::Failed | State::Cancelled | State::Stopped
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRequest {
    pub source: String,
    pub symbol: String,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub source: String,
    pub symbol: String,
    pub from: String,
    pub to: String,
    pub paid: bool,
    pub state: State,
    pub next_day: Option<String>,
    pub days_total: usize,
    pub days_done: usize,
    pub bars: u64,
    pub bytes: u64,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
}

struct Job {
    id: String,
    user_id: Option<i64>,
    source: String,
    symbol: String,
    from: NaiveDate,
    to: NaiveDate,
    paid: bool,
    state: State,
    next_day: NaiveDate,
    days_total: usize,
    days_done: usize,
    bars: u64,
    bytes: u64,
    created_at: i64,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    error: Option<String>,
    log: Vec<Value>,
    pause_requested: bool,
    cancel_requested: bool,
}

impl Job {
    fn view(&self) -> JobView {
        JobView {
            id: self.id.clone(),
            source: self.source.clone(),
            symbol: self.symbol.clone(),
            from: self.from.format("%Y-%m-%d").to_string(),
            to: self.to.format("%Y-%m-%d").to_string(),
            paid: self.paid,
            state: self.state,
            next_day: (self.next_day <= self.to)
                .then(|| self.next_day.format("%Y-%m-%d").to_string()),
            days_total: self.days_total,
            days_done: self.days_done,
            bars: self.bars,
            bytes: self.bytes,
            created_at: self.created_at,
            started_at: self.started_at,
            finished_at: self.finished_at,
            error: self.error.clone(),
        }
    }
}

#[derive(Default)]
struct Inner {
    jobs: Vec<Job>,
}

/// The single background slot plus the jobs it runs. Only one job may be in
/// the `Running` state; a second started job waits in `Queued`.
pub struct Service {
    inner: Mutex<Inner>,
    slot: tokio::sync::Mutex<()>,
    budget: u64,
}

impl Default for Service {
    fn default() -> Self {
        Self::new(budget_from_env())
    }
}

impl Service {
    pub fn new(budget: u64) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            slot: tokio::sync::Mutex::new(()),
            budget,
        }
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn create(
        &self,
        request: &JobRequest,
        from: NaiveDate,
        to: NaiveDate,
        paid: bool,
        user_id: Option<i64>,
    ) -> Result<JobView, String> {
        let days = history_import::date_range(from, to)?;
        let now = crate::now_seconds();
        let mut inner = self.lock();
        let base = format!("hj{now}");
        let mut id = base.clone();
        let mut counter = 0u32;
        while inner.jobs.iter().any(|job| job.id == id) {
            counter += 1;
            id = format!("{base}-{counter}");
        }
        let job = Job {
            id: id.clone(),
            user_id,
            source: request.source.clone(),
            symbol: request.symbol.clone(),
            from,
            to,
            paid,
            state: State::Pending,
            next_day: from,
            days_total: days.len(),
            days_done: 0,
            bars: 0,
            bytes: 0,
            created_at: now,
            started_at: None,
            finished_at: None,
            error: None,
            log: Vec::new(),
            pause_requested: false,
            cancel_requested: false,
        };
        let view = job.view();
        inner.jobs.push(job);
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
        Ok(view)
    }

    pub fn list(&self, user_id: Option<i64>) -> Vec<JobView> {
        self.lock()
            .jobs
            .iter()
            .filter(|job| job.user_id == user_id)
            .map(Job::view)
            .collect()
    }

    pub fn get(&self, id: &str, user_id: Option<i64>) -> Option<JobView> {
        self.lock()
            .jobs
            .iter()
            .find(|job| job.id == id && job.user_id == user_id)
            .map(Job::view)
    }

    pub fn log(&self, id: &str, user_id: Option<i64>) -> Option<Vec<Value>> {
        self.lock()
            .jobs
            .iter()
            .find(|job| job.id == id && job.user_id == user_id)
            .map(|job| job.log.clone())
    }

    fn conflict(message: &'static str) -> ApiError {
        ApiError::new(StatusCode::CONFLICT, "bad_state", message)
    }

    pub fn start(&self, id: &str, user_id: Option<i64>) -> Result<Option<JobView>, ApiError> {
        let mut inner = self.lock();
        let Some(job) = inner
            .jobs
            .iter_mut()
            .find(|job| job.id == id && job.user_id == user_id)
        else {
            return Ok(None);
        };
        match job.state {
            State::Pending => {
                job.state = State::Queued;
                Ok(Some(job.view()))
            }
            State::Queued | State::Running => Ok(Some(job.view())),
            _ => Err(Self::conflict("only a pending job can be started")),
        }
    }

    pub fn pause(&self, id: &str, user_id: Option<i64>) -> Result<Option<JobView>, ApiError> {
        let mut inner = self.lock();
        let Some(job) = inner
            .jobs
            .iter_mut()
            .find(|job| job.id == id && job.user_id == user_id)
        else {
            return Ok(None);
        };
        match job.state {
            State::Pending | State::Queued | State::Paused => {
                job.state = State::Paused;
                job.pause_requested = false;
                Ok(Some(job.view()))
            }
            State::Running => {
                job.pause_requested = true;
                Ok(Some(job.view()))
            }
            _ => Err(Self::conflict("a finished job cannot be paused")),
        }
    }

    pub fn resume(&self, id: &str, user_id: Option<i64>) -> Result<Option<JobView>, ApiError> {
        let mut inner = self.lock();
        let Some(job) = inner
            .jobs
            .iter_mut()
            .find(|job| job.id == id && job.user_id == user_id)
        else {
            return Ok(None);
        };
        match job.state {
            State::Paused => {
                job.state = State::Queued;
                job.pause_requested = false;
                Ok(Some(job.view()))
            }
            State::Running => {
                // Pause + resume before the current day finishes is not a stop:
                // clear the pending pause so the running worker carries on.
                job.pause_requested = false;
                Ok(Some(job.view()))
            }
            State::Queued => Ok(Some(job.view())),
            _ => Err(Self::conflict("only a paused job can be resumed")),
        }
    }

    pub fn cancel(&self, id: &str, user_id: Option<i64>) -> Result<Option<JobView>, ApiError> {
        let mut inner = self.lock();
        let Some(job) = inner
            .jobs
            .iter_mut()
            .find(|job| job.id == id && job.user_id == user_id)
        else {
            return Ok(None);
        };
        if job.state.finished() {
            return Ok(Some(job.view()));
        }
        job.cancel_requested = true;
        match job.state {
            State::Pending | State::Queued | State::Paused => {
                job.state = State::Cancelled;
                job.finished_at = Some(crate::now_seconds());
            }
            State::Running => {}
            _ => {}
        }
        Ok(Some(job.view()))
    }

    fn next_task(&self, id: &str) -> Option<JobRequest> {
        let mut inner = self.lock();
        let job = inner.jobs.iter_mut().find(|job| job.id == id)?;
        if job.state != State::Running {
            return None;
        }
        if job.cancel_requested {
            job.state = State::Cancelled;
            job.finished_at = Some(crate::now_seconds());
            return None;
        }
        if job.pause_requested {
            job.pause_requested = false;
            job.state = State::Paused;
            return None;
        }
        if job.next_day > job.to {
            job.state = State::Done;
            job.finished_at = Some(crate::now_seconds());
            return None;
        }
        Some(JobRequest {
            source: job.source.clone(),
            symbol: job.symbol.clone(),
            from: job.next_day.format("%Y-%m-%d").to_string(),
            to: job.to.format("%Y-%m-%d").to_string(),
        })
    }

    fn begin(&self, id: &str) -> Option<()> {
        let mut inner = self.lock();
        let job = inner.jobs.iter_mut().find(|job| job.id == id)?;
        if job.state != State::Queued {
            return None;
        }
        if job.cancel_requested {
            job.state = State::Cancelled;
            job.finished_at = Some(crate::now_seconds());
            return None;
        }
        if job.pause_requested {
            job.pause_requested = false;
            job.state = State::Paused;
            return None;
        }
        job.state = State::Running;
        if job.started_at.is_none() {
            job.started_at = Some(crate::now_seconds());
        }
        Some(())
    }

    fn current_day(&self, id: &str) -> Option<(NaiveDate, String, String)> {
        let inner = self.lock();
        let job = inner.jobs.iter().find(|job| job.id == id)?;
        Some((job.next_day, job.source.clone(), job.symbol.clone()))
    }

    fn finish_day(&self, id: &str, day: NaiveDate, imported: Option<ImportedDay>) -> bool {
        let mut inner = self.lock();
        let Some(job) = inner.jobs.iter_mut().find(|job| job.id == id) else {
            return false;
        };
        job.days_done += 1;
        if let Some(imported) = imported {
            job.bars += imported.bars;
            job.bytes += imported.bytes;
            job.log.push(json!({
                "entry": "day",
                "day": imported.day.format("%Y-%m-%d").to_string(),
                "bars": imported.bars,
                "bytes": imported.bytes,
                "datasetHash": imported.dataset_hash,
                "at": crate::now_seconds(),
            }));
        }
        if let Some(next) = day.succ_opt() {
            job.next_day = next;
        }
        if job.cancel_requested {
            job.state = State::Cancelled;
            job.finished_at = Some(crate::now_seconds());
            return false;
        }
        if job.pause_requested {
            job.pause_requested = false;
            job.state = State::Paused;
            return false;
        }
        true
    }

    fn fail(&self, id: &str, state: State, error: String) {
        let mut inner = self.lock();
        if let Some(job) = inner.jobs.iter_mut().find(|job| job.id == id) {
            job.state = state;
            job.error = Some(error);
            job.finished_at = Some(crate::now_seconds());
        }
    }
}

/// Spawn the worker for one created/started job. The service's slot mutex
/// serialises it against every other job worker.
pub fn spawn_job(state: AppState, id: String) {
    tokio::spawn(async move {
        run_job(state, id).await;
    });
}

async fn run_job(state: AppState, id: String) {
    let service = state.history_jobs();
    let _permit = service.slot.lock().await;
    if service.begin(&id).is_none() {
        return;
    }
    let store = state.history();
    if let Err(error) = store.reconcile_manifest().await {
        service.fail(&id, State::Failed, error);
        return;
    }
    let mut last_fetch: Option<Instant> = None;
    loop {
        let Some(request) = service.next_task(&id) else {
            return;
        };
        let Some((day, source_kind, symbol)) = service.current_day(&id) else {
            return;
        };
        let Some(source) = state.history_source(&source_kind) else {
            service.fail(
                &id,
                State::Failed,
                format!("unknown history source `{source_kind}`"),
            );
            return;
        };
        match store.imported_days(&symbol, source.kind(), day, day).await {
            Ok(already) if already.contains(&day) => {
                if !service.finish_day(&id, day, None) {
                    return;
                }
                continue;
            }
            Ok(_) => {}
            Err(error) => {
                service.fail(&id, State::Failed, error);
                return;
            }
        }
        let plan = match source.plan_day(&symbol, day) {
            Ok(plan) => plan,
            Err(error) => {
                service.fail(&id, State::Failed, error);
                return;
            }
        };
        if let Some(last) = last_fetch {
            let interval = source.request_interval();
            let next = last + interval;
            if next > Instant::now() {
                tokio::time::sleep(next - Instant::now()).await;
            }
        }
        last_fetch = Some(Instant::now());
        let result = history_import::write_day(
            &store,
            source.as_ref(),
            &request.symbol,
            day,
            crate::now_seconds(),
            Some((service.budget(), plan.bytes)),
        )
        .await;
        match result {
            Ok(imported) => {
                if !service.finish_day(&id, day, imported) {
                    return;
                }
            }
            Err(error) if error.starts_with("disk budget exceeded") => {
                service.fail(&id, State::Stopped, error);
                return;
            }
            Err(error) => {
                service.fail(&id, State::Failed, error);
                return;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub source: String,
    pub symbol: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub dry_run: bool,
}

fn parse_date(flag: &str, text: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("`{flag}` must be yyyy-mm-dd"),
        )
    })
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

fn scope_error(scope: &str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "scope",
        format!("the API token does not carry the required scope: {scope}"),
    )
}

async fn auth_token(
    state: &AppState,
    auth: Option<&AuthInfo>,
) -> Result<Option<TokenRow>, ApiError> {
    let Some(id) = auth.and_then(AuthInfo::token_id) else {
        return Ok(None);
    };
    crate::api_tokens::by_id(state, id)
        .await?
        .ok_or_else(ApiError::unauthorized)
        .map(Some)
}

async fn require_spend(
    state: &AppState,
    auth: Option<&AuthInfo>,
    paid: bool,
) -> Result<(), ApiError> {
    if !paid {
        return Ok(());
    }
    if let Some(token) = auth_token(state, auth).await? {
        if !token.scopes.iter().any(|scope| scope == "spend") {
            return Err(scope_error("spend"));
        }
    }
    Ok(())
}

fn require_journal_token(token: &TokenRow) -> Result<(), ApiError> {
    if token.scopes.iter().any(|scope| scope == "journal") {
        Ok(())
    } else {
        Err(scope_error("journal"))
    }
}

async fn resolve_source(state: &AppState, kind: &str) -> Result<Arc<dyn HistorySource>, ApiError> {
    state
        .history_source(kind)
        .ok_or_else(|| bad(format!("unknown history source `{kind}`")))
}

fn parse_range(body: &CreateBody) -> Result<(NaiveDate, NaiveDate, usize), ApiError> {
    let from = parse_date("from", &body.from)?;
    let to = parse_date("to", &body.to)?;
    if from > to {
        return Err(bad("`from` must not be after `to`"));
    }
    if body.symbol.trim().is_empty() {
        return Err(bad("`symbol` is required"));
    }
    let days = history_import::date_range(from, to).map_err(bad)?.len();
    Ok((from, to, days))
}

fn plan_json(plan: &DayPlan) -> Value {
    json!({
        "day": plan.day.format("%Y-%m-%d").to_string(),
        "description": plan.description,
        "bytes": plan.bytes,
    })
}

async fn estimate(
    state: &AppState,
    source: Arc<dyn HistorySource>,
    body: &CreateBody,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Value, ApiError> {
    let summary = history_import::import(
        &state.history(),
        source.as_ref(),
        &ImportOptions {
            symbol: body.symbol.clone(),
            from,
            to,
            dry_run: true,
        },
    )
    .await
    .map_err(bad)?;
    Ok(json!({
        "dryRun": true,
        "source": body.source,
        "symbol": body.symbol,
        "paid": source.costs_money(),
        "daysPlanned": summary.days_planned,
        "daysSkipped": summary.days_skipped,
        "bytes": summary.bytes,
        "plans": summary.plans.iter().map(plan_json).collect::<Vec<_>>(),
    }))
}

async fn create_inner(
    state: &AppState,
    auth: Option<&AuthInfo>,
    body: &CreateBody,
    token: Option<&TokenRow>,
) -> Result<Value, ApiError> {
    let user_id = Some(crate::auth::acting_user(state, auth).await?);
    let (from, to, _days) = parse_range(body)?;
    let source = resolve_source(state, &body.source).await?;
    let paid = source.costs_money();
    if let Some(token) = token {
        require_journal_token(token)?;
        if !body.dry_run && paid && !token.scopes.iter().any(|scope| scope == "spend") {
            return Err(scope_error("spend"));
        }
    } else if !body.dry_run {
        require_spend(state, auth, paid).await?;
    }
    if body.dry_run {
        return estimate(state, source, body, from, to).await;
    }
    let request = JobRequest {
        source: body.source.clone(),
        symbol: body.symbol.clone(),
        from: body.from.clone(),
        to: body.to.clone(),
    };
    let view = state
        .history_jobs()
        .create(&request, from, to, paid, user_id)
        .map_err(bad)?;
    Ok(json!(view))
}

pub async fn list(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth).await?;
    Ok(Json(json!({
        "jobs": state.history_jobs().list(Some(user_id)),
    })))
}

pub async fn create(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let token = auth_token(&state, auth_ref).await?;
    create_inner(&state, auth_ref, &body, token.as_ref())
        .await
        .map(Json)
}

pub async fn get(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth).await?;
    state
        .history_jobs()
        .get(&id, Some(user_id))
        .map(|job| Json(json!(job)))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))
}

pub async fn log_route(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth).await?;
    let log = state
        .history_jobs()
        .log(&id, Some(user_id))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))?;
    Ok(Json(json!({ "id": id, "log": log })))
}

async fn view_or_404(state: &AppState, id: &str, user_id: i64) -> Result<JobView, ApiError> {
    state
        .history_jobs()
        .get(id, Some(user_id))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))
}

pub async fn start(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth_ref).await?;
    let current = view_or_404(&state, &id, user_id).await?;
    require_spend(&state, auth_ref, current.paid).await?;
    let view = state
        .history_jobs()
        .start(&id, Some(user_id))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))?;
    spawn_job(state.clone(), id);
    Ok(Json(json!(view)))
}

pub async fn resume(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth_ref).await?;
    let current = view_or_404(&state, &id, user_id).await?;
    require_spend(&state, auth_ref, current.paid).await?;
    let view = state
        .history_jobs()
        .resume(&id, Some(user_id))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))?;
    spawn_job(state.clone(), id);
    Ok(Json(json!(view)))
}

pub async fn pause(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth_ref).await?;
    let view = state
        .history_jobs()
        .pause(&id, Some(user_id))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))?;
    Ok(Json(json!(view)))
}

pub async fn cancel(
    AxumState(state): AxumState<AppState>,
    auth: Option<Extension<AuthInfo>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let auth_ref = auth.as_ref().map(|Extension(info)| info);
    let user_id = crate::auth::acting_user(&state, auth_ref).await?;
    let view = state
        .history_jobs()
        .cancel(&id, Some(user_id))?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job"))?;
    Ok(Json(json!(view)))
}

/// MCP `history_jobs`: read lists/reads, journal tokens may estimate, a paid
/// real pull additionally needs `spend`.
pub(crate) async fn mcp_tool(
    state: &AppState,
    token: &TokenRow,
    args: &Value,
) -> Result<Value, ApiError> {
    let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
    let user_id = match token.user_id {
        Some(id) => id,
        None => crate::users::resolve_owner_id(&state.pool)
            .await
            .ok_or_else(ApiError::unauthorized)?,
    };
    let id = args.get("id").and_then(Value::as_str);
    let job_action = |action: &str| -> Result<(), ApiError> {
        require_journal_token(token)?;
        let _ = action;
        Ok(())
    };
    match action {
        "list" => Ok(json!({ "jobs": state.history_jobs().list(Some(user_id)) })),
        "get" => {
            let id = id.ok_or_else(|| bad("`id` is required"))?;
            let view = view_or_404(state, id, user_id).await?;
            Ok(json!(view))
        }
        "log" => {
            let id = id.ok_or_else(|| bad("`id` is required"))?;
            let log = state.history_jobs().log(id, Some(user_id)).ok_or_else(|| {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job")
            })?;
            Ok(json!({ "id": id, "log": log }))
        }
        "dry_run" | "create" => {
            job_action(action)?;
            let body = CreateBody {
                source: args
                    .get("source")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad("`source` is required"))?
                    .to_owned(),
                symbol: args
                    .get("symbol")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad("`symbol` is required"))?
                    .to_owned(),
                from: args
                    .get("from")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad("`from` is required"))?
                    .to_owned(),
                to: args
                    .get("to")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad("`to` is required"))?
                    .to_owned(),
                dry_run: action == "dry_run"
                    || args.get("dryRun").and_then(Value::as_bool) == Some(true),
            };
            let (from, to, _) = parse_range(&body)?;
            let source = resolve_source(state, &body.source).await?;
            let paid = source.costs_money();
            if !body.dry_run && paid && !token.scopes.iter().any(|scope| scope == "spend") {
                return Err(scope_error("spend"));
            }
            if body.dry_run {
                estimate(state, source, &body, from, to).await
            } else {
                let request = JobRequest {
                    source: body.source.clone(),
                    symbol: body.symbol.clone(),
                    from: body.from.clone(),
                    to: body.to.clone(),
                };
                let view = state
                    .history_jobs()
                    .create(&request, from, to, paid, Some(user_id))
                    .map_err(bad)?;
                Ok(json!(view))
            }
        }
        "start" | "resume" => {
            job_action(action)?;
            let id = id.ok_or_else(|| bad("`id` is required"))?;
            let current = view_or_404(state, id, user_id).await?;
            if current.paid && !token.scopes.iter().any(|scope| scope == "spend") {
                return Err(scope_error("spend"));
            }
            let view = if action == "start" {
                state.history_jobs().start(id, Some(user_id))?
            } else {
                state.history_jobs().resume(id, Some(user_id))?
            }
            .ok_or_else(|| {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job")
            })?;
            spawn_job(state.clone(), id.to_owned());
            Ok(json!(view))
        }
        "pause" | "cancel" => {
            job_action(action)?;
            let id = id.ok_or_else(|| bad("`id` is required"))?;
            let view = if action == "pause" {
                state.history_jobs().pause(id, Some(user_id))?
            } else {
                state.history_jobs().cancel(id, Some(user_id))?
            }
            .ok_or_else(|| {
                ApiError::new(StatusCode::NOT_FOUND, "not_found", "unknown history job")
            })?;
            Ok(json!(view))
        }
        other => Err(bad(format!("unknown history jobs action {other:?}"))),
    }
}

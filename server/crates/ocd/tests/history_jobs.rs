//! 65.3a — background history download jobs: one at a time, pause/resume on
//! the next day, disk budget stop, and the `spend` scope gate.

mod support;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use axum::http::{Method, StatusCode};
use chrono::NaiveDate;
use ocd::{
    history::{HistoryStore, NewBatch},
    history_import::{DayDownload, DayPlan, HistorySource, SourceFuture},
    AppState,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::time::{timeout, Duration};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-history-jobs-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn date(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("date")
}

fn bars(day: NaiveDate) -> Vec<ocd::history::Bar> {
    let start = day
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc()
        .timestamp();
    vec![
        ocd::history::Bar {
            ts: start + 60,
            o: 1.1,
            h: 1.12,
            l: 1.09,
            c: 1.11,
            v: 1.0,
            n_ticks: 2,
        },
        ocd::history::Bar {
            ts: start + 120,
            o: 1.11,
            h: 1.13,
            l: 1.10,
            c: 1.12,
            v: 1.0,
            n_ticks: 2,
        },
    ]
}

/// A controllable fake source. No vendor is involved.
struct FakeSource {
    kind: &'static str,
    paid: bool,
    plan_bytes: u64,
    interval_ms: u64,
    block_day: Option<NaiveDate>,
    started: Arc<Notify>,
    gate: Arc<Notify>,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    fetched: Arc<Mutex<Vec<String>>>,
}

impl FakeSource {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            paid: false,
            plan_bytes: 10,
            interval_ms: 0,
            block_day: None,
            started: Arc::new(Notify::new()),
            gate: Arc::new(Notify::new()),
            active: Arc::new(AtomicUsize::new(0)),
            max_active: Arc::new(AtomicUsize::new(0)),
            fetched: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn paid(mut self) -> Self {
        self.paid = true;
        self
    }

    fn bytes(mut self, bytes: u64) -> Self {
        self.plan_bytes = bytes;
        self
    }

    fn interval_ms(mut self, ms: u64) -> Self {
        self.interval_ms = ms;
        self
    }

    fn hold_day(mut self, day: &str) -> Self {
        self.block_day = Some(date(day));
        self
    }
}

impl HistorySource for FakeSource {
    fn kind(&self) -> &str {
        self.kind
    }
    fn venue(&self) -> &str {
        "fake-venue"
    }
    fn price_side(&self) -> &str {
        "mid"
    }
    fn request_interval(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.interval_ms)
    }
    fn costs_money(&self) -> bool {
        self.paid
    }
    fn plan_day(&self, _symbol: &str, day: NaiveDate) -> Result<DayPlan, String> {
        Ok(DayPlan {
            day,
            description: format!("fake {day}"),
            bytes: self.plan_bytes,
        })
    }
    fn fetch_day<'a>(&'a self, _symbol: &'a str, day: NaiveDate) -> SourceFuture<'a, DayDownload> {
        Box::pin(async move {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            if self.block_day == Some(day) {
                self.started.notify_one();
                self.gate.notified().await;
            }
            self.fetched
                .lock()
                .expect("fetched")
                .push(day.format("%Y-%m-%d").to_string());
            self.active.fetch_sub(1, Ordering::SeqCst);
            let bars = bars(day);
            Ok(DayDownload {
                bars,
                bytes: self.plan_bytes,
            })
        })
    }
}

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK, "login");
    support::session_cookie(&response)
}

async fn mint(state: &AppState, session: &str, label: &str, scopes: &str) -> String {
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    let token = format!("ocd_{label}_{}", "a".repeat(40));
    let hash: String = Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let id = format!("tok-{label}");
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at, user_id) \
         VALUES (?, ?, 'ocd_', ?, ?, 1, ?)",
    )
    .bind(&id)
    .bind(label)
    .bind(&hash)
    .bind(scopes)
    .bind(user_id)
    .execute(&state.pool)
    .await
    .expect("token");
    let _ = session;
    token
}

async fn session_call(
    state: &AppState,
    session: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = support::call(state, support::session_request(method, uri, body, session)).await;
    let status = response.status();
    (status, support::body(response).await)
}

async fn bearer_call(
    state: &AppState,
    token: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = support::call(state, support::bearer_request(method, uri, body, token)).await;
    let status = response.status();
    (status, support::body(response).await)
}

async fn wait_state(state: &AppState, session: &str, id: &str, wanted: &[&str]) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (status, job) = session_call(
            state,
            session,
            Method::GET,
            &format!("/api/history/jobs/{id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if wanted.contains(&job["state"].as_str().unwrap_or_default()) {
            return job;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "job did not reach {wanted:?}: {job}"
        );
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn create_job(state: &AppState, session: &str, source: &str, from: &str, to: &str) -> String {
    let (status, job) = session_call(
        state,
        session,
        Method::POST,
        "/api/history/jobs",
        Some(json!({ "source": source, "symbol": "EURUSD", "from": from, "to": to })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["state"], "pending", "{job}");
    job["id"].as_str().expect("job id").to_owned()
}

fn dir_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            total += dir_bytes(&path);
        } else {
            total += meta.len();
        }
    }
    total
}

async fn write_other_day(root: &PathBuf, day: &str) {
    let store = HistoryStore::new(root);
    let day = date(day);
    let bars = bars(day);
    store
        .write_batch(
            "GBPUSD",
            2024,
            &NewBatch {
                source: "other",
                venue: "other",
                symbol_in_source: "GBPUSD",
                price_side: "mid",
                tf: "1m",
                batch_id: "other-batch",
                imported_at: 1,
            },
            &bars,
        )
        .await
        .expect("other batch");
}

async fn batch_count(root: &PathBuf) -> i64 {
    let store = HistoryStore::new(root);
    let path = store.file_path("EURUSD", 2024);
    if !path.is_file() {
        return 0;
    }
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("open history");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meta")
        .fetch_one(&pool)
        .await
        .expect("meta count");
    pool.close().await;
    count
}

#[tokio::test]
async fn one_job_runs_at_a_time() {
    let root = temp("serial");
    let source = FakeSource::new("fake_serial").hold_day("2024-01-01");
    let started = source.started.clone();
    let gate = source.gate.clone();
    let max_active = source.max_active.clone();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;

    let first = create_job(&state, &session, "fake_serial", "2024-01-01", "2024-01-01").await;
    let second = create_job(&state, &session, "fake_serial", "2024-01-02", "2024-01-02").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{first}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{second}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("first job fetched");
    let (_, queued) = session_call(
        &state,
        &session,
        Method::GET,
        &format!("/api/history/jobs/{second}"),
        None,
    )
    .await;
    assert_ne!(
        queued["state"], "running",
        "second job ran concurrently: {queued}"
    );

    // The first job holds the single running slot until its gate opens.
    sleep_gate(&gate).await;
    wait_state(&state, &session, &first, &["done"]).await;
    wait_state(&state, &session, &second, &["done"]).await;
    assert_eq!(max_active.load(Ordering::SeqCst), 1, "two jobs ran at once");
}

async fn sleep_gate(gate: &Arc<Notify>) {
    gate.notify_one();
}

#[tokio::test]
async fn pause_and_resume_continue_on_the_next_day() {
    let root = temp("pause");
    let source = FakeSource::new("fake_pause").hold_day("2024-01-01");
    let started = source.started.clone();
    let gate = source.gate.clone();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;
    let id = create_job(&state, &session, "fake_pause", "2024-01-01", "2024-01-02").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("first day started");

    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/pause"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    gate.notify_one();
    let paused = wait_state(&state, &session, &id, &["paused"]).await;
    assert_eq!(paused["nextDay"], "2024-01-02", "{paused}");
    assert_eq!(paused["daysDone"], 1, "{paused}");
    assert_eq!(
        batch_count(&root).await,
        1,
        "the loop did not stop after day 1"
    );

    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/resume"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let done = wait_state(&state, &session, &id, &["done"]).await;
    assert_eq!(done["daysDone"], 2, "{done}");
    assert_eq!(batch_count(&root).await, 2, "resume did not finish day 2");
    let (_, log) = session_call(
        &state,
        &session,
        Method::GET,
        &format!("/api/history/jobs/{id}/log"),
        None,
    )
    .await;
    assert_eq!(log["log"].as_array().map(Vec::len), Some(2), "{log}");
}

#[tokio::test]
async fn a_full_disk_budget_stops_before_writing_the_next_day() {
    let root = temp("budget");
    let source = FakeSource::new("fake_budget").bytes(145_000);
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source))
        .with_history_budget(150_000);
    let session = login(&state).await;
    let id = create_job(&state, &session, "fake_budget", "2024-01-01", "2024-01-03").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let stopped = wait_state(&state, &session, &id, &["stopped"]).await;
    assert!(
        stopped["error"]
            .as_str()
            .unwrap_or_default()
            .contains("disk budget"),
        "{stopped}"
    );
    assert_eq!(batch_count(&root).await, 1, "wrote past the budget");
}

#[tokio::test]
async fn a_token_without_spend_can_estimate_but_not_start_a_paid_job() {
    let root = temp("spend");
    let source = FakeSource::new("fake_paid").paid();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;
    let token = mint(&state, &session, "agent", r#"["read","journal"]"#).await;
    let spender = mint(&state, &session, "spender", r#"["read","journal","spend"]"#).await;

    // Dry run is a journal-level estimate: allowed, and returns the paid flag.
    let (status, estimate) = bearer_call(
        &state,
        &token,
        Method::POST,
        "/api/history/jobs",
        Some(json!({
            "source": "fake_paid",
            "symbol": "EURUSD",
            "from": "2024-01-01",
            "to": "2024-01-02",
            "dryRun": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{estimate}");
    assert_eq!(estimate["dryRun"], true, "{estimate}");
    assert_eq!(estimate["paid"], true, "{estimate}");
    assert_eq!(estimate["daysPlanned"], 2, "{estimate}");
    assert_eq!(estimate["bytes"], 20, "{estimate}");

    // A journal token may not create a paid download.
    let (status, refused) = bearer_call(
        &state,
        &token,
        Method::POST,
        "/api/history/jobs",
        Some(json!({
            "source": "fake_paid",
            "symbol": "EURUSD",
            "from": "2024-01-01",
            "to": "2024-01-02"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"]["code"], "scope", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("spend"),
        "{refused}"
    );

    // Owner session creates the paid job; the token still may not start it.
    let id = create_job(&state, &session, "fake_paid", "2024-01-01", "2024-01-02").await;
    let (status, refused) = bearer_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"]["code"], "scope", "{refused}");

    // An explicit spend token can start it.
    let (status, started) = bearer_call(
        &state,
        &spender,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    wait_state(&state, &session, &id, &["done"]).await;
}

#[tokio::test]
async fn mcp_can_estimate_a_paid_pull_but_not_create_it() {
    let root = temp("mcp");
    let source = FakeSource::new("fake_paid_mcp").paid();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;
    let token = mint(&state, &session, "mcp-agent", r#"["read","journal"]"#).await;

    let mcp = |name: &str, args: Value| {
        let token = token.clone();
        let state = state.clone();
        let name = name.to_owned();
        async move {
            let payload = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": args }
            });
            let response = support::call(
                &state,
                support::bearer_request(Method::POST, "/mcp", Some(payload), &token),
            )
            .await;
            support::body(response).await
        }
    };
    let estimated = mcp(
        "history_jobs",
        json!({
            "action": "dry_run", "source": "fake_paid_mcp",
            "symbol": "EURUSD", "from": "2024-01-01", "to": "2024-01-02"
        }),
    )
    .await;
    let result = &estimated["result"];
    assert_eq!(result["isError"], false, "{estimated}");
    let data: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().expect("text")).expect("json");
    assert_eq!(data["paid"], true, "{data}");
    assert_eq!(data["daysPlanned"], 2, "{data}");

    let refused = mcp(
        "history_jobs",
        json!({
            "action": "create", "source": "fake_paid_mcp",
            "symbol": "EURUSD", "from": "2024-01-01", "to": "2024-01-02"
        }),
    )
    .await;
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let error = refused["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(error.contains("spend"), "{refused}");
}

#[tokio::test]
async fn the_budget_check_happens_under_the_history_write_lock() {
    let root = temp("budget-lock");
    let source = FakeSource::new("fake_lock").bytes(10).interval_ms(400);
    let fetched = source.fetched.clone();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source))
        .with_history_budget(50_000);
    let session = login(&state).await;
    let id = create_job(&state, &session, "fake_lock", "2024-12-31", "2025-01-01").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Wait for day 1 to finish, then let the worker enter day 2's rate sleep
    // before another writer adds history bytes.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while fetched.lock().expect("fetched").is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "day 1 never fetched"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    write_other_day(&root, "2024-01-01").await;
    let stopped = wait_state(&state, &session, &id, &["stopped", "failed"]).await;
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    assert!(
        dir_bytes(&root) <= 50_000,
        "history root grew past the budget: {} bytes",
        dir_bytes(&root)
    );
}

#[tokio::test]
async fn a_small_estimate_cannot_write_a_database_past_the_disk_budget() {
    let root = temp("budget-actual");
    let source = FakeSource::new("fake_actual").bytes(10);
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source))
        .with_history_budget(1_500);
    let session = login(&state).await;
    let id = create_job(&state, &session, "fake_actual", "2024-01-01", "2024-01-02").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let stopped = wait_state(&state, &session, &id, &["stopped", "failed"]).await;
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    assert!(
        dir_bytes(&root) <= 1_500,
        "history root grew past the budget: {} bytes",
        dir_bytes(&root)
    );
}

#[tokio::test]
async fn resume_before_the_paused_day_finishes_continues_to_done() {
    let root = temp("pause-resume-race");
    let source = FakeSource::new("fake_race").hold_day("2024-01-01");
    let started = source.started.clone();
    let gate = source.gate.clone();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;
    let id = create_job(&state, &session, "fake_race", "2024-01-01", "2024-01-02").await;
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/start"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("day 1 started");
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/pause"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = session_call(
        &state,
        &session,
        Method::POST,
        &format!("/api/history/jobs/{id}/resume"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    gate.notify_one();
    let done = timeout(
        Duration::from_secs(5),
        wait_state(&state, &session, &id, &["done"]),
    )
    .await
    .expect("job stayed paused after an early resume");
    assert_eq!(done["state"], "done", "{done}");
}

#[tokio::test]
async fn a_journal_only_token_can_dry_run_over_mcp() {
    let root = temp("mcp-journal");
    let source = FakeSource::new("fake_paid_journal").paid();
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&root)
        .with_history_source(Arc::new(source));
    let session = login(&state).await;
    let token = mint(&state, &session, "journal-only", r#"["journal"]"#).await;
    let payload = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "history_jobs",
            "arguments": {
                "action": "dry_run", "source": "fake_paid_journal",
                "symbol": "EURUSD", "from": "2024-01-01", "to": "2024-01-02"
            }
        }
    });
    let response = support::call(
        &state,
        support::bearer_request(Method::POST, "/mcp", Some(payload), &token),
    )
    .await;
    let reply = support::body(response).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
}

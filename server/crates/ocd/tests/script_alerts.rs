//! 73.13 — server-side script alerts: the owner's applied pointer is the only
//! gate, runs happen once per closed chart bar, and every alert uses the
//! existing notifier and event paths.

mod support;
use support::{body_of, call};

use axum::http::{header, Method, StatusCode};
use ocd::{
    archive::{Archive, Candle},
    db,
    notifier::{Notification, Notifier, NotifierError, SendFuture},
    script_alerts::Engine,
    AppState,
};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{sleep, timeout};

const BASE: i64 = 1_800_000_000;
const TICK: &str = "1e-5";

fn bar(time: i64, close: f64) -> Candle {
    Candle {
        time,
        open: close - 0.0001,
        high: close + 0.0002,
        low: close - 0.0002,
        close,
        volume: 1.0,
    }
}

fn alert_source(marker: &str) -> String {
    format!(
        r#"indicator({{
  id: "server.alert",
  name: "Server alert",
  alerts: {{ hit: {{ title: "Hit" }} }},
  inputs: {{ label: input.string("default") }},
  bar(c) {{
    c.alert("hit", "{marker}:" + c.symbol + ":" + c.timeframe + ":" + c.inputs.label + ":" + c.time, {{ freq: "onBarClose" }});
  }},
}});"#
    )
}

#[derive(Default)]
struct Capture {
    items: Arc<Mutex<Vec<Notification>>>,
    users: Arc<Mutex<Vec<Option<i64>>>>,
}

impl Capture {
    fn messages(&self) -> Vec<String> {
        self.items
            .lock()
            .expect("capture")
            .iter()
            .map(|item| item.message.clone())
            .collect()
    }

    fn users(&self) -> Vec<Option<i64>> {
        self.users.lock().expect("capture users").clone()
    }

    fn record(&self, user_id: Option<i64>, notification: &Notification) {
        self.items
            .lock()
            .expect("capture")
            .push(notification.clone());
        self.users.lock().expect("capture users").push(user_id);
    }
}

impl Notifier for Capture {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a> {
        self.record(None, notification);
        Box::pin(async { Ok::<(), NotifierError>(()) })
    }

    fn per_user(&self) -> bool {
        true
    }

    fn send_to_user<'a>(&'a self, user_id: i64, notification: &'a Notification) -> SendFuture<'a> {
        self.record(Some(user_id), notification);
        Box::pin(async { Ok::<(), NotifierError>(()) })
    }

    fn name(&self) -> &'static str {
        "capture"
    }
}

#[derive(Default)]
struct GlobalCapture(Arc<Mutex<Vec<String>>>);

impl GlobalCapture {
    fn messages(&self) -> Vec<String> {
        self.0.lock().expect("global capture").clone()
    }
}

impl Notifier for GlobalCapture {
    fn send<'a>(&'a self, notification: &'a Notification) -> SendFuture<'a> {
        self.0
            .lock()
            .expect("global capture")
            .push(notification.message.clone());
        Box::pin(async { Ok::<(), NotifierError>(()) })
    }

    fn name(&self) -> &'static str {
        "global-capture"
    }
}

async fn login(state: &AppState, name: &str, password: &str) -> String {
    let response = support::login_as_response(state, name, password).await;
    assert_eq!(response.status(), StatusCode::OK, "login as {name}");
    support::session_cookie(&response)
}

async fn session_call(
    state: &AppState,
    session: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = call(state, support::session_request(method, uri, body, session)).await;
    (response.status(), body_of(response).await)
}

async fn bearer_call(
    state: &AppState,
    token: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = call(state, support::bearer_request(method, uri, body, token)).await;
    (response.status(), body_of(response).await)
}

async fn create_script(state: &AppState, session: &str, name: &str, source: &str) -> String {
    let (status, body) = session_call(
        state,
        session,
        Method::POST,
        "/api/scripts",
        Some(json!({ "name": name, "kind": "indicator", "source": source })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["id"].as_str().expect("script id").to_owned()
}

async fn arm(state: &AppState, session: &str, id: &str, body: Value) -> (StatusCode, Value) {
    session_call(
        state,
        session,
        Method::PATCH,
        &format!("/api/scripts/{id}/arm"),
        Some(body),
    )
    .await
}

async fn seed(state: &AppState, symbol: &str, bars: &[Candle]) {
    Archive::new(state.pool.clone())
        .write_m1("oanda", symbol, TICK, bars)
        .await
        .expect("seed bars");
}

async fn prime_last_bar(state: &AppState, id: &str, last: i64) {
    sqlx::query("UPDATE scripts SET arm_last_bar_time = ? WHERE id = ?")
        .bind(last)
        .bind(id)
        .execute(&state.pool)
        .await
        .expect("prime last bar");
}

async fn arm_and_seed(
    state: &AppState,
    session: &str,
    name: &str,
    source: &str,
    bars: &[Candle],
) -> String {
    let id = create_script(state, session, name, source).await;
    let (status, armed) = arm(
        state,
        session,
        &id,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    seed(state, "EURUSD", bars).await;
    prime_last_bar(state, &id, BASE - 60).await;
    id
}

async fn wait_messages(capture: &Capture, count: usize) -> Vec<String> {
    timeout(Duration::from_secs(3), async {
        loop {
            let messages = capture.messages();
            if messages.len() >= count {
                return messages;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("only got {:?}", capture.messages()))
}

async fn mint_token(state: &AppState, session: &str) -> (String, String) {
    let _ = call(
        state,
        support::session_request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            session,
        ),
    )
    .await;
    let unlocked = call(
        state,
        support::session_request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            session,
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK, "unlock");
    let trading = unlocked
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_trading=")
        .expect("trading cookie")
        .to_owned();
    let minted = call(
        state,
        support::scoped_request(
            Method::POST,
            "/api/api-tokens",
            Some(json!({ "label": "script agent", "scopes": ["read", "journal"] })),
            Some(session),
            Some(&trading),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(minted.status(), StatusCode::OK, "mint");
    let body = body_of(minted).await;
    (
        body["token"].as_str().expect("token").to_owned(),
        body["tokenInfo"]["id"].as_str().expect("id").to_owned(),
    )
}

#[tokio::test]
async fn an_armed_script_fires_once_per_closed_bar_and_notifies_and_logs_script_fields() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let id = create_script(&state, &owner, "Server alert", &alert_source("owner")).await;
    let (status, armed) = arm(
        &state,
        &owner,
        &id,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m", "inputs": { "label": "live" } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    assert_eq!(armed["armOnServer"], true);

    seed(&state, "EURUSD", &[bar(BASE, 1.1)]).await;
    prime_last_bar(&state, &id, BASE - 60).await;

    let capture = Arc::new(Capture::default());
    let engine = Engine::new(state.clone(), vec![capture.clone() as Arc<dyn Notifier>]);
    let mut events = state.subscribe();
    engine.process_due(BASE + 60).await.expect("run due");

    let messages = wait_messages(&capture, 1).await;
    assert_eq!(messages, ["owner:EURUSD:1m:live:1800000000"]);
    let event = timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(ocd::ServerEvent::Alert {
                symbol,
                ts,
                message,
                script_id,
                script_version,
                bar_time,
                ..
            }) = events.recv().await
            {
                return (symbol, ts, message, script_id, script_version, bar_time);
            }
        }
    })
    .await
    .expect("alert event");
    assert_eq!(event.0, "EURUSD");
    assert_eq!(event.1, BASE);
    assert_eq!(event.2, "owner:EURUSD:1m:live:1800000000");
    assert_eq!(event.3.as_deref(), Some(id.as_str()));
    assert_eq!(event.4, Some(1));
    assert_eq!(event.5, Some(BASE));

    let stored: (String, i64, i64, String, String) = sqlx::query_as(
        "SELECT script_id, script_version, bar_time, symbol, message FROM alert_events",
    )
    .fetch_one(&state.pool)
    .await
    .expect("alert log");
    assert_eq!(stored.0, id);
    assert_eq!(stored.1, 1);
    assert_eq!(stored.2, BASE);
    assert_eq!(stored.3, "EURUSD");
    assert_eq!(stored.4, "owner:EURUSD:1m:live:1800000000");

    // Same closed bar again: not repeated.
    engine.process_due(BASE + 60).await.expect("same bar");
    assert_eq!(capture.messages().len(), 1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(count, 1);

    // The next closed bar fires once more.
    seed(&state, "EURUSD", &[bar(BASE, 1.1), bar(BASE + 60, 1.2)]).await;
    engine.process_due(BASE + 120).await.expect("next bar");
    let messages = wait_messages(&capture, 2).await;
    assert_eq!(messages[1], "owner:EURUSD:1m:live:1800000060");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(count, 2);

    let (status, list) =
        session_call(&state, &owner, Method::GET, "/api/scripts/armed", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let rows = list["armed"].as_array().expect("armed rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["scriptId"], id);
    assert_eq!(rows[0]["symbol"], "EURUSD");
    assert_eq!(rows[0]["interval"], "1m");
    assert_eq!(rows[0]["lastBarTime"], BASE + 60);
    assert!(rows[0]["lastRunAt"].as_i64().unwrap_or(0) > 0);
    assert!(rows[0]["lastDurationMs"].as_i64().is_some());
    assert!(rows[0]["lastError"].is_null());
}

#[tokio::test]
async fn drafts_agent_versions_imports_and_pending_requests_never_arm_or_run() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let (token, _token_id) = mint_token(&state, &owner).await;

    // Legacy import is applied by the importer, not by the owner's Apply; it
    // must not run on the server.
    let legacy = json!([{
        "id": "legacy-import",
        "name": "Legacy import",
        "source": alert_source("imported")
    }]);
    let (status, put) = session_call(
        &state,
        &owner,
        Method::PUT,
        "/api/kv/oc_scripts",
        Some(json!({ "value": legacy.to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{put}");
    let (status, list) = session_call(&state, &owner, Method::GET, "/api/scripts", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let imported = list
        .as_array()
        .expect("scripts")
        .iter()
        .find(|row| row["id"] == "legacy-import")
        .expect("imported script")["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let (status, refused) = arm(
        &state,
        &owner,
        &imported,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "not_applied");

    // An owner's applied version is armable even when a newer owner draft and
    // an agent version are waiting; the runtime uses only the applied version.
    let id = create_script(&state, &owner, "Applied", &alert_source("owner-v1")).await;
    let (status, saved) = session_call(
        &state,
        &owner,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": alert_source("owner-draft"), "parent": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, saved) = bearer_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": alert_source("agent-v3"), "parent": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let request_id = "pending-apply-1";
    sqlx::query(
        "INSERT INTO script_apply_requests (id, user_id, script_id, version, requested_by, state, created_at) \
         SELECT ?, id, ?, 3, 'agent:test', 'pending', 1 FROM users WHERE name = 'owner'",
    )
    .bind(request_id)
    .bind(&id)
    .execute(&state.pool)
    .await
    .expect("pending request");
    let (status, armed) = arm(
        &state,
        &owner,
        &id,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    seed(&state, "EURUSD", &[bar(BASE, 1.1)]).await;
    prime_last_bar(&state, &id, BASE - 60).await;
    let capture = Arc::new(Capture::default());
    let engine = Engine::new(state.clone(), vec![capture.clone() as Arc<dyn Notifier>]);
    engine.process_due(BASE + 60).await.expect("run");
    let messages = wait_messages(&capture, 1).await;
    assert!(messages[0].starts_with("owner-v1:"), "{messages:?}");
    assert!(!capture
        .messages()
        .iter()
        .any(|m| m.starts_with("owner-draft:") || m.starts_with("agent-v3:")));

    // An agent's own script has no applied pointer and cannot arm. A token
    // cannot arm even the owner's script; and even after the owner confirms an
    // agent request, an agent-authored version is not server-armable.
    let (status, created) = bearer_call(
        &state,
        &token,
        Method::POST,
        "/api/scripts",
        Some(json!({ "name": "Agent script", "kind": "indicator", "source": alert_source("agent-script") })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let agent_id = created["id"].as_str().expect("agent script id").to_owned();
    let (status, refused) = arm(
        &state,
        &owner,
        &agent_id,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (status, refused) = arm(
        &state,
        &owner,
        "missing-script",
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    let (status, refused) = bearer_call(
        &state,
        &token,
        Method::PATCH,
        &format!("/api/scripts/{id}/arm"),
        Some(json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"]["code"], "session_required");

    let owner_script =
        create_script(&state, &owner, "Agent target", &alert_source("owner-base")).await;
    let (_, saved) = bearer_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{owner_script}/versions"),
        Some(json!({ "source": alert_source("agent-version"), "parent": 1 })),
    )
    .await;
    assert_eq!(saved["version"]["number"], 2);
    sqlx::query(
        "INSERT INTO script_apply_requests (id, user_id, script_id, version, requested_by, state, created_at) \
         SELECT ?, id, ?, 2, 'agent:test', 'pending', 1 FROM users WHERE name = 'owner'",
    )
    .bind("pending-apply-2")
    .bind(&owner_script)
    .execute(&state.pool)
    .await
    .expect("request");
    let (status, confirmed) = session_call(
        &state,
        &owner,
        Method::POST,
        "/api/scripts/apply-requests/pending-apply-2/confirm",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    let (status, refused) = arm(
        &state,
        &owner,
        &owner_script,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "not_applied");
}

#[tokio::test]
async fn a_runaway_script_stops_at_the_deadline_and_the_third_failure_disarms_it() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let source = r#"indicator({
      id: "busy",
      name: "Busy loop",
      bar(c) { while (true) {} },
    });"#;
    let id = arm_and_seed(
        &state,
        &owner,
        "Busy loop",
        source,
        &[bar(BASE, 1.1), bar(BASE + 60, 1.2), bar(BASE + 120, 1.3)],
    )
    .await;

    let capture = Arc::new(Capture::default());
    let engine = Engine::new(state.clone(), vec![capture.clone() as Arc<dyn Notifier>]);
    for index in 0..3 {
        engine
            .process_due(BASE + 60 * (index + 1))
            .await
            .expect("tick");
        let row: (i64, i64, Option<i64>, Option<String>) = sqlx::query_as(
            "SELECT armed, arm_limit_failures, arm_last_duration_ms, arm_last_error \
             FROM scripts WHERE id = ?",
        )
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("script row");
        if index < 2 {
            assert_eq!(row.0, 1, "still armed after failure {}", index + 1);
            assert_eq!(row.1, index + 1);
        } else {
            assert_eq!(row.0, 0, "disarmed after three limit failures");
            assert_eq!(row.1, 3);
        }
        assert!(row.2.is_some(), "duration recorded");
        let error = row.3.unwrap_or_default();
        assert!(
            error.contains("time budget")
                || error.contains("limit")
                || error.contains("interrupted"),
            "{error:?}"
        );
    }
    let messages = wait_messages(&capture, 1).await;
    assert!(
        messages
            .iter()
            .any(|message| message.contains("disarmed") && message.contains("Busy loop")),
        "{messages:?}"
    );
    let alerts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM alert_events WHERE kind <> 'script_disarmed'")
            .fetch_one(&state.pool)
            .await
            .expect("alerts");
    assert_eq!(
        alerts, 0,
        "a disarmed runaway script never fires its own alerts"
    );
    let disarm_messages: Vec<String> = sqlx::query_scalar(
        "SELECT message FROM alert_events WHERE kind = 'script_disarmed' ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await
    .expect("disarm events");
    assert_eq!(disarm_messages.len(), 1, "{disarm_messages:?}");
    assert!(
        disarm_messages[0].contains("Busy loop"),
        "{disarm_messages:?}"
    );
    let (status, detail) = session_call(
        &state,
        &owner,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["armOnServer"], false);
    assert_eq!(detail["armLimitFailures"], 3);
    assert!(detail["armLastError"]
        .as_str()
        .is_some_and(|text| !text.is_empty()));
    assert!(detail["armLastDurationMs"].as_i64().is_some());
}

#[tokio::test]
async fn a_runtime_error_does_not_reset_the_limit_failure_streak() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let source = format!(
        r#"indicator({{
          id: "streak",
          name: "Streak",
          bar(c) {{
            if (!c.isLast) return;
            if (c.time === {}) throw new Error("normal runtime error");
            while (true) {{}}
          }},
        }});"#,
        BASE + 60
    );
    let id = arm_and_seed(
        &state,
        &owner,
        "Streak",
        &source,
        &[
            bar(BASE, 1.1),
            bar(BASE + 60, 1.2),
            bar(BASE + 120, 1.3),
            bar(BASE + 180, 1.4),
        ],
    )
    .await;
    let engine = Engine::new(state.clone(), vec![]);
    for index in 0..4 {
        engine
            .process_due(BASE + 60 * (index + 1))
            .await
            .expect("tick");
        if index == 1 {
            let row: (i64, i64, String) = sqlx::query_as(
                "SELECT armed, arm_limit_failures, COALESCE(arm_last_error, '') FROM scripts WHERE id = ?",
            )
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
            assert_eq!(row.0, 1, "runtime error does not disarm by itself");
            assert_eq!(row.1, 1, "runtime error keeps the limit streak");
            assert!(row.2.contains("normal runtime error"), "{row:?}");
        }
    }
    let row: (i64, i64) =
        sqlx::query_as("SELECT armed, arm_limit_failures FROM scripts WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(row, (0, 3));
}

#[tokio::test]
async fn history_bars_never_fire_alerts_on_the_server() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let source = r#"indicator({
      id: "history",
      name: "Every bar",
      alerts: { hit: { title: "Hit" } },
      bar(c) { c.alert("hit", "at:" + c.time); },
    });"#;
    arm_and_seed(
        &state,
        &owner,
        "Every bar",
        source,
        &[bar(BASE, 1.1), bar(BASE + 60, 1.2)],
    )
    .await;
    let capture = Arc::new(Capture::default());
    let engine = Engine::new(state.clone(), vec![capture.clone() as Arc<dyn Notifier>]);
    engine.process_due(BASE + 120).await.expect("tick");
    let messages = wait_messages(&capture, 1).await;
    assert_eq!(messages, [format!("at:{}", BASE + 60)]);
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("events");
    assert_eq!(events, 1);
}

#[tokio::test]
async fn a_memory_limit_failure_is_counted_and_told_to_the_owner() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let source = r#"indicator({
      id: "memory",
      name: "Memory hog",
      bar(c) {
        const keep = [];
        while (true) keep.push("x".repeat(1024 * 1024));
      },
    });"#;
    let id = arm_and_seed(
        &state,
        &owner,
        "Memory hog",
        source,
        &[bar(BASE, 1.1), bar(BASE + 60, 1.2), bar(BASE + 120, 1.3)],
    )
    .await;
    let engine = Engine::new(state.clone(), vec![]);
    for index in 0..3 {
        engine
            .process_due(BASE + 60 * (index + 1))
            .await
            .expect("tick");
    }
    let row: (i64, i64, String) = sqlx::query_as(
        "SELECT armed, arm_limit_failures, COALESCE(arm_last_error, '') FROM scripts WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .expect("row");
    assert_eq!(row.0, 0, "memory failures disarm after three: {row:?}");
    assert_eq!(row.1, 3);
    assert!(
        row.2.to_ascii_lowercase().contains("memory")
            || row.2.to_ascii_lowercase().contains("limit"),
        "{row:?}"
    );
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM alert_events WHERE kind = 'script_disarmed' AND script_id = ?",
    )
    .bind(&id)
    .fetch_one(&state.pool)
    .await
    .expect("events");
    assert_eq!(events, 1);
}

#[tokio::test]
async fn the_user_and_total_limits_are_enforced_and_each_users_list_is_its_own() {
    let (state, owner, second) = support::two_user_state().await;
    let (status, defaults) =
        session_call(&state, &owner, Method::GET, "/api/scripts/armed", None).await;
    assert_eq!(status, StatusCode::OK, "{defaults}");
    assert_eq!(defaults["limits"]["perUser"], 20);
    assert_eq!(defaults["limits"]["total"], 100);
    let (status, setting) = session_call(
        &state,
        &owner,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(json!({ "value": json!({ "scriptArmPerUser": 1, "scriptArmTotal": 1 }).to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{setting}");
    let a = create_script(&state, &owner, "Owner A", &alert_source("a")).await;
    let c = create_script(&state, &owner, "Owner C", &alert_source("c")).await;
    let b = create_script(&state, &second, "Second B", &alert_source("b")).await;

    let (status, armed) = arm(
        &state,
        &owner,
        &a,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    let (status, refused) = arm(
        &state,
        &owner,
        &c,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "arm_limit");
    let (status, refused) = arm(
        &state,
        &second,
        &b,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "arm_limit");

    let (status, changed) = session_call(
        &state,
        &owner,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(json!({ "value": json!({ "scriptArmPerUser": 1, "scriptArmTotal": 2 }).to_string() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    let (status, armed) = arm(
        &state,
        &second,
        &b,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{armed}");

    let (_, owner_list) =
        session_call(&state, &owner, Method::GET, "/api/scripts/armed", None).await;
    let names: Vec<&str> = owner_list["armed"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["scriptId"].as_str())
        .collect();
    assert_eq!(names, [a.as_str()]);
    let (_, second_list) =
        session_call(&state, &second, Method::GET, "/api/scripts/armed", None).await;
    let names: Vec<&str> = second_list["armed"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["scriptId"].as_str())
        .collect();
    assert_eq!(names, [b.as_str()]);
    let (status, refused) = arm(&state, &second, &a, json!({ "enabled": false })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
}

#[tokio::test]
async fn one_users_scripts_never_see_another_users_symbols_or_settings() {
    let (state, owner, second) = support::two_user_state().await;
    let owner_script = create_script(&state, &owner, "Owner alert", &alert_source("owner")).await;
    let second_script =
        create_script(&state, &second, "Second alert", &alert_source("second")).await;
    for (session, id, symbol, label) in [
        (&owner, &owner_script, "EURUSD", "owner-settings"),
        (&second, &second_script, "GBPUSD", "second-settings"),
    ] {
        let (status, armed) = arm(
            &state,
            session,
            id,
            json!({ "enabled": true, "symbol": symbol, "interval": "1m", "inputs": { "label": label } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{armed}");
        prime_last_bar(&state, id, BASE - 60).await;
    }
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&state.pool)
        .await
        .expect("owner id");
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second id");
    seed(&state, "EURUSD", &[bar(BASE, 1.1)]).await;
    let capture = Arc::new(Capture::default());
    let global = Arc::new(GlobalCapture::default());
    let engine = Engine::new(
        state.clone(),
        vec![
            capture.clone() as Arc<dyn Notifier>,
            global.clone() as Arc<dyn Notifier>,
        ],
    );
    engine.process_due(BASE + 60).await.expect("tick");
    let messages = wait_messages(&capture, 1).await;
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0], "owner:EURUSD:1m:owner-settings:1800000000");
    assert_eq!(capture.users(), [Some(owner_id)]);
    assert_eq!(
        global.messages().len(),
        1,
        "owner's channel gets the owner's alert"
    );

    seed(&state, "GBPUSD", &[bar(BASE, 1.3)]).await;
    // The missing GBPUSD bar backed off for one second; the next poll after
    // the backoff finds the seeded fixture bar.
    engine.process_due(BASE + 61).await.expect("tick");
    let messages = wait_messages(&capture, 2).await;
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(messages[1], "second:GBPUSD:1m:second-settings:1800000000");
    assert_eq!(capture.users(), [Some(owner_id), Some(second_id)]);
    assert_eq!(
        global.messages().len(),
        1,
        "another user's script alert never reaches the owner's global channel"
    );
}

#[tokio::test]
async fn a_restart_does_not_repeat_an_alert_for_a_bar_already_fired() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let owner = login(&state, "owner", "secret").await;
    let id = arm_and_seed(
        &state,
        &owner,
        "Restart alert",
        &alert_source("restart"),
        &[bar(BASE, 1.1)],
    )
    .await;
    let capture = Arc::new(Capture::default());
    let notifier: Arc<dyn Notifier> = capture.clone();
    let first = Engine::new(state.clone(), vec![notifier.clone()]);
    first.process_due(BASE + 60).await.expect("first");
    assert_eq!(wait_messages(&capture, 1).await.len(), 1);

    // Simulate a restart that forgot the in-memory bar pointer; the persisted
    // fired key still prevents a repeated alert.
    prime_last_bar(&state, &id, BASE - 60).await;
    let restarted = Engine::new(state.clone(), vec![notifier]);
    restarted.process_due(BASE + 60).await.expect("again");
    sleep(Duration::from_millis(50)).await;
    assert_eq!(capture.messages().len(), 1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn the_kill_switch_and_kill_all_disarm_server_scripts() {
    let (state, owner, second) = support::two_user_state().await;
    let owner_script = create_script(&state, &owner, "Owner armed", &alert_source("owner")).await;
    let second_script =
        create_script(&state, &second, "Second armed", &alert_source("second")).await;
    for (session, id) in [(&owner, &owner_script), (&second, &second_script)] {
        let (status, armed) = arm(
            &state,
            session,
            id,
            json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{armed}");
    }
    let killed = call(
        &state,
        support::session_request(Method::POST, "/api/trading/kill", None, &owner),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK);
    let armed: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT armed FROM scripts WHERE id = ?), (SELECT armed FROM scripts WHERE id = ?)",
    )
    .bind(&owner_script)
    .bind(&second_script)
    .fetch_one(&state.pool)
    .await
    .expect("armed flags");
    assert_eq!(armed, (0, 1), "only the caller's scripts disarm");

    let (status, rearmed) = arm(
        &state,
        &owner,
        &owner_script,
        json!({ "enabled": true, "symbol": "EURUSD", "interval": "1m" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rearmed}");
    let killed = call(
        &state,
        support::session_request(Method::POST, "/api/trading/kill-all", None, &owner),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK);
    let armed: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT armed FROM scripts WHERE id = ?), (SELECT armed FROM scripts WHERE id = ?)",
    )
    .bind(&owner_script)
    .bind(&second_script)
    .fetch_one(&state.pool)
    .await
    .expect("armed flags");
    assert_eq!(armed, (0, 0));
}

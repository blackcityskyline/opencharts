//! 42.9 — automatic trade screenshots, with a fake ws client.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Option<Vec<u8>>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let mut request = builder
        .body(body.map_or_else(Body::empty, Body::from))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" }).to_string().into_bytes()),
            None,
        ),
    )
    .await;
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(b"capture body");
    bytes
}

async fn settings(state: &AppState, auto: bool, events: &[&str]) {
    let value = json!({
        "autoShots": auto,
        "tfs": ["M5", "M15", "H1"],
        "events": events,
        "window": 60,
        "timezone": "utc",
    });
    let updated =
        sqlx::query("UPDATE kv SET value = ?, deleted = 0 WHERE key = 'oc_journal_settings'")
            .bind(value.to_string())
            .execute(&state.pool)
            .await
            .expect("settings");
    if updated.rows_affected() == 0 {
        sqlx::query(
            "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted) \
             SELECT id, 'oc_journal_settings', ?, 1, 1, 0 FROM users ORDER BY id LIMIT 1",
        )
        .bind(value.to_string())
        .execute(&state.pool)
        .await
        .expect("settings");
    }
}

async fn owner_id(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner")
}

async fn account(state: &AppState, id: &str) {
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, created_at) \
         VALUES (?, ?, 'paper', 'demo', 1)",
    )
    .bind(id)
    .bind(id)
    .execute(&state.pool)
    .await
    .expect("account");
}

/// One open manual trade, prices in display units.
async fn trade(state: &AppState, session: &str, account: &str, opened: i64) -> String {
    let body = json!({
        "accountId": account,
        "symbol": "EURUSD",
        "tickSize": 0.0001,
        "tickValue": 10.0,
        "contractSize": 100_000.0,
        "fills": [{
            "ts": opened, "kind": "entry", "side": "buy",
            "price": 1.1, "lots": 1.0, "commission": 0.0,
        }],
        "tags": [],
    });
    let response = call(
        state,
        request(
            Method::POST,
            "/api/journal/trades",
            Some(body.to_string().into_bytes()),
            Some(session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json(response).await["trade"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn counts(state: &AppState) -> (i64, i64) {
    let requests = sqlx::query_scalar("SELECT COUNT(*) FROM capture_requests")
        .fetch_one(&state.pool)
        .await
        .expect("requests");
    let links = sqlx::query_scalar("SELECT COUNT(*) FROM trade_captures")
        .fetch_one(&state.pool)
        .await
        .expect("links");
    (requests, links)
}

async fn statuses(state: &AppState) -> Vec<(String, String)> {
    sqlx::query_as("SELECT tf, status FROM capture_requests ORDER BY tf")
        .fetch_all(&state.pool)
        .await
        .expect("statuses")
}

#[tokio::test]
async fn one_entry_reaches_the_active_client_per_timeframe() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    account(&state, "acc").await;
    settings(&state, true, &["entry"]).await;

    let (_id, mut messages, _clock) = state.captures().register(Some(owner_id(&state).await));
    let trade_id = trade(&state, &session, "acc", 1_700_000_000).await;
    assert!(!trade_id.is_empty());

    // The requests are created in one statement batch, so their ids (and thus
    // the delivery order) are arbitrary: compare the set.
    let mut seen = Vec::new();
    for _ in 0..3 {
        let message: Value = serde_json::from_str(
            &tokio::time::timeout(std::time::Duration::from_secs(1), messages.recv())
                .await
                .expect("a capture message")
                .expect("message"),
        )
        .expect("json");
        assert_eq!(message["t"], "capture");
        assert_eq!(message["request"]["symbol"], "EURUSD");
        assert_eq!(message["request"]["window"], 60);
        assert_eq!(message["request"]["timezone"], "utc");
        assert!(message["request"]["viewState"]["chartType"].is_string());
        // The renderer needs the trade's levels, not just its symbol.
        assert_eq!(message["request"]["trade"]["side"], "long");
        assert_eq!(message["request"]["trade"]["entry"], 1.1);
        assert_eq!(message["request"]["trade"]["lots"], 1.0);
        seen.push(message["request"]["tf"].as_str().unwrap().to_owned());
    }
    seen.sort();
    assert_eq!(seen, ["H1", "M15", "M5"]);
    assert_eq!(counts(&state).await, (3, 3));
    assert!(statuses(&state)
        .await
        .iter()
        .all(|(_, status)| status == "served"));
}

#[tokio::test]
async fn two_accounts_at_one_entry_share_the_files_but_not_the_rows() {
    let root = std::env::temp_dir().join(format!("ocd-captures-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp dir");
    std::env::set_var("OCD_DATA_DIR", &root);
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    account(&state, "acc-a").await;
    account(&state, "acc-b").await;
    settings(&state, true, &["entry"]).await;
    let (_id, _messages, _clock) = state.captures().register(Some(owner_id(&state).await));

    let opened = 1_700_000_000;
    let first = trade(&state, &session, "acc-a", opened).await;
    let second = trade(&state, &session, "acc-b", opened).await;
    assert_ne!(first, second);

    assert_eq!(counts(&state).await, (3, 6), "3 files, 6 trade rows");
    // One capture upload serves both trades' detail.
    let capture: String = sqlx::query_scalar("SELECT id FROM capture_requests WHERE tf = 'M5'")
        .fetch_one(&state.pool)
        .await
        .expect("request");
    let uploaded = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/captures/{capture}"),
            Some(png()),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(uploaded.status(), StatusCode::CREATED);
    for trade in [&first, &second] {
        let detail = json(
            call(
                &state,
                request(
                    Method::GET,
                    &format!("/api/journal/trades/{trade}"),
                    None,
                    Some(&session),
                ),
            )
            .await,
        )
        .await;
        let shared = detail["attachments"].as_array().unwrap();
        assert_eq!(shared.len(), 1, "the one shared file is on both trades");
        assert_eq!(shared[0]["kind"], "auto");
        assert_eq!(shared[0]["fidelity"], "full");
        assert_eq!(shared[0]["tf"], "M5");
    }
    let attachment: String =
        sqlx::query_scalar("SELECT attachment_id FROM capture_requests WHERE tf = 'M5'")
            .fetch_one(&state.pool)
            .await
            .expect("attachment");
    assert!(!attachment.is_empty());
    std::env::remove_var("OCD_DATA_DIR");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_request_waits_for_a_client_and_expires_after_48_hours() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    account(&state, "acc").await;
    settings(&state, true, &["entry"]).await;

    // No client: the request is stored and stays pending.
    trade(&state, &session, "acc", 1_700_000_000).await;
    assert_eq!(counts(&state).await, (3, 3));
    assert!(statuses(&state)
        .await
        .iter()
        .all(|(_, status)| status == "pending"));

    // A tab connecting takes them.
    let (_id, mut messages, _clock) = state.captures().register(Some(owner_id(&state).await));
    let served = state
        .capture_service()
        .serve_pending()
        .await
        .expect("serve");
    assert_eq!(served, 3);
    for _ in 0..3 {
        let message = tokio::time::timeout(std::time::Duration::from_secs(1), messages.recv())
            .await
            .expect("message")
            .expect("text");
        assert!(message.contains("\"capture\""));
    }

    // An old request is expired, never served.
    let old = "2020-01-01";
    sqlx::query("UPDATE capture_requests SET status = 'pending', created_at = 1")
        .execute(&state.pool)
        .await
        .expect("age");
    let expired = state
        .capture_service()
        .serve_pending()
        .await
        .expect("expire");
    assert_eq!(expired, 0);
    assert!(statuses(&state)
        .await
        .iter()
        .all(|(_, status)| status == "expired"));
    let _ = old;
}

#[tokio::test]
async fn a_failing_render_retries_then_marks_failed_and_keeps_the_trade() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    account(&state, "acc").await;
    settings(&state, true, &["entry"]).await;
    let (_id, _messages, _clock) = state.captures().register(Some(owner_id(&state).await));
    let trade = trade(&state, &session, "acc", 1_700_000_000).await;

    let capture: String = sqlx::query_scalar("SELECT id FROM capture_requests WHERE tf = 'M5'")
        .fetch_one(&state.pool)
        .await
        .expect("request");
    for attempt in 1..=3 {
        let response = call(
            &state,
            request(
                Method::POST,
                &format!("/api/journal/captures/{capture}/fail"),
                Some(
                    json!({ "reason": "no canvas in the tab" })
                        .to_string()
                        .into_bytes(),
                ),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json(response).await;
        assert_eq!(body["attempts"], attempt);
        assert_eq!(
            body["status"],
            if attempt < 3 { "pending" } else { "failed" }
        );
    }
    let (status, reason): (String, Option<String>) =
        sqlx::query_as("SELECT status, reason FROM capture_requests WHERE id = ?")
            .bind(&capture)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(status, "failed");
    assert_eq!(reason.as_deref(), Some("no canvas in the tab"));

    // The trade is untouched by the failed capture.
    let detail = json(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/journal/trades/{trade}"),
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(detail["status"], "open");
    assert_eq!(detail["symbol"], "EURUSD");
}

//! 42.13 — journal CSV import: preview, mapping, idempotency and the report.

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

async fn json(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) })),
    )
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

const GENERIC: &str = "time,symbol,side,lots,entry,exit,pnl,commission\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,1.10000,1.12000,300,-2\n\
1700000000,EURUSD,sell,0.5,1.10000,1.09000,50,-1\n";

fn mapping() -> Value {
    json!({
        "time": "time",
        "symbol": "symbol",
        "side": "side",
        "lots": "lots",
        "entry": "entry",
        "exit": "exit",
        "pnl": "pnl",
        "commission": "commission",
    })
}

async fn post(state: &AppState, path: &str, body: Value, session: &str) -> (StatusCode, Value) {
    json(
        call(
            state,
            request(
                Method::POST,
                path,
                Some(body.to_string().into_bytes()),
                Some(session),
            ),
        )
        .await,
    )
    .await
}

#[tokio::test]
async fn preview_reads_the_header_and_guesses_the_mapping() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let (status, body) = post(
        &state,
        "/api/journal/import/preview",
        json!({ "csv": GENERIC }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["headers"][0], "time");
    assert_eq!(body["headers"][7], "commission");
    assert_eq!(body["rows"].as_array().expect("rows").len(), 2);
    assert_eq!(body["rows"][0][0], "2023-11-14 22:13:20");
    assert_eq!(body["mapping"]["pnl"], "pnl");
    assert_eq!(body["saved"], false);
}

#[tokio::test]
async fn importing_twice_adds_nothing_and_keeps_the_preset() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;

    let (status, report) = post(
        &state,
        "/api/journal/import",
        json!({ "csv": GENERIC, "mapping": mapping() }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["imported"], 2);
    assert_eq!(report["skipped"], 0);
    assert_eq!(report["failed"], 0);
    assert_eq!(report["preset"], true);

    let (_, list) = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/trades?source=import",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(list["total"], 2);
    for trade in list["trades"].as_array().expect("trades") {
        assert_eq!(trade["source"], "import");
        assert_eq!(trade["status"], "closed");
        let entry = trade["entryAvg"].as_f64().expect("entry");
        assert!((entry - 1.1).abs() < 1e-9);
        // The generic preset has no close-time column: unknown, never guessed.
        assert_eq!(trade["closedAt"], Value::Null);
        assert_eq!(trade["closeTimeUnknown"], true);
        let net = trade["net"].as_f64().expect("net");
        let gross = trade["gross"].as_f64().expect("gross");
        let commission = trade["commission"].as_f64().expect("commission");
        assert!((net - (gross + commission)).abs() < 1e-9);
    }

    let first_id = list["trades"][0]["id"].as_str().expect("id").to_owned();
    let service = ocd::journal::JournalService::new(state.pool.clone());
    service
        .refresh_trade(&first_id, None)
        .await
        .expect("refresh");
    let (mae, pending): (Option<i64>, i64) =
        sqlx::query_as("SELECT mae, pending_context FROM trades WHERE id = ?")
            .bind(&first_id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(
        (mae, pending),
        (None, 0),
        "a flagged row is skipped, not zeroed"
    );

    let (status, second) = post(
        &state,
        "/api/journal/import",
        json!({ "csv": GENERIC, "mapping": mapping() }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second["imported"], 0);
    assert_eq!(second["skipped"], 2);

    let (_, preview) = post(
        &state,
        "/api/journal/import/preview",
        json!({ "csv": GENERIC }),
        &session,
    )
    .await;
    assert_eq!(preview["saved"], true);
    assert_eq!(preview["mapping"], mapping());
}

#[tokio::test]
async fn a_bad_row_is_reported_and_the_others_import() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let csv = "time,symbol,side,lots,entry,exit,pnl,commission\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,1.10000,1.12000,300,0\n\
not a time,EURUSD,buy,1.0,1.10000,1.12000,300,0\n\
2023-11-14 22:13:20,EURUSD,sideways,1.0,1.10000,1.12000,300,0\n\
2023-11-14 22:13:20,EURUSD,buy,zero,1.10000,1.12000,300,0\n";

    let (status, report) = post(
        &state,
        "/api/journal/import",
        json!({ "csv": csv, "mapping": mapping() }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["imported"], 1);
    assert_eq!(report["failed"], 3);
    let errors = report["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 3);
    assert_eq!(errors[0]["row"], 3);
    assert_eq!(errors[1]["row"], 4);
    assert_eq!(errors[2]["row"], 5);
    assert!(errors[0]["message"]
        .as_str()
        .expect("message")
        .contains("time"));
}

#[tokio::test]
async fn a_closed_column_gives_the_real_hold_time() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let csv = "time,symbol,side,lots,entry,exit,closed,pnl,commission\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,1.10000,1.12000,2023-11-14 23:13:20,300,0\n";
    let (status, report) = post(
        &state,
        "/api/journal/import",
        json!({
            "csv": csv,
            "mapping": {
                "time": "time", "symbol": "symbol", "side": "side", "lots": "lots",
                "entry": "entry", "exit": "exit", "closed": "closed", "pnl": "pnl",
                "commission": "commission"
            }
        }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    let (_, list) = json(
        call(
            &state,
            request(Method::GET, "/api/journal/trades", None, Some(&session)),
        )
        .await,
    )
    .await;
    let trade = &list["trades"][0];
    assert_eq!(trade["closeTimeUnknown"], false);
    assert_eq!(
        trade["closedAt"].as_i64().expect("closed") - trade["openedAt"].as_i64().expect("open"),
        3600
    );
}

#[tokio::test]
async fn the_account_is_part_of_the_idempotency_key() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         created_at, user_id) VALUES ('acc', 'Practice', 'oanda', 'demo', 'Prop', '[]', '', 1, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("account");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         created_at, user_id) VALUES ('other', 'Other', 'oanda', 'demo', 'Prop', '[]', '', 1, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("other account");

    for (index, account) in ["acc", "acc", "other"].iter().enumerate() {
        let (status, report) = post(
            &state,
            "/api/journal/import",
            json!({ "csv": GENERIC, "mapping": mapping(), "accountId": account }),
            &session,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let expected = [2, 0, 2][index];
        assert_eq!(report["imported"], expected, "{account}: {report}");
    }
}

#[tokio::test]
async fn a_failed_row_does_not_roll_back_the_good_ones() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let csv = "time,symbol,side,lots,entry,exit,pnl,commission\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,1.10000,1.12000,300,0\n\
broken,EURUSD,buy,1.0,1.10000,1.12000,300,0\n";
    let (_, report) = post(
        &state,
        "/api/journal/import",
        json!({ "csv": csv, "mapping": mapping() }),
        &session,
    )
    .await;
    assert_eq!(report["imported"], 1);
    let (_, list) = json(
        call(
            &state,
            request(Method::GET, "/api/journal/trades", None, Some(&session)),
        )
        .await,
    )
    .await;
    assert_eq!(list["total"], 1);
}

#[tokio::test]
async fn import_refuses_a_foreign_or_missing_account_and_bad_numbers() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    ocd::users::create_user(&state.pool, "second", "pw2")
        .await
        .expect("second user");
    let second_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'second'")
        .fetch_one(&state.pool)
        .await
        .expect("second");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         created_at, user_id) VALUES ('theirs', 'Theirs', 'oanda', 'demo', 'Prop', '[]', '', 1, ?)",
    )
    .bind(second_id)
    .execute(&state.pool)
    .await
    .expect("foreign account");

    for account in ["missing", "theirs"] {
        let (status, report) = post(
            &state,
            "/api/journal/import",
            json!({ "csv": GENERIC, "mapping": mapping(), "accountId": account }),
            &session,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{account}: {report}");
    }

    // NaN and infinity are not numbers; neither is a negative price.
    let csv = "time,symbol,side,lots,entry,exit,pnl,commission\n\
2023-11-14 22:13:20,EURUSD,buy,NaN,1.10000,1.12000,300,0\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,inf,1.12000,300,0\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,-1.10000,1.12000,300,0\n\
2023-11-14 22:13:20,EURUSD,buy,1.0,1e-5,1.12000,300,0\n";
    let (status, report) = post(
        &state,
        "/api/journal/import",
        json!({ "csv": csv, "mapping": mapping() }),
        &session,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["failed"], 3, "{report}");
    assert_eq!(report["imported"], 1, "{report}");

    // Scientific notation says how many decimals the tick has.
    let (_, list) = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/trades?source=import&limit=1",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let entry = list["trades"][0]["entryAvg"].as_f64().expect("entry");
    assert!((entry - 0.00001).abs() < 1e-12, "{list}");
    let owner_accounts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM trades WHERE user_id = ?")
            .bind(owner_id)
            .fetch_one(&state.pool)
            .await
            .expect("count");
    assert_eq!(owner_accounts, 1, "the four rows: one imported, three refused");
}

//! 42.12 — journal export: obsidian zip, csv, filters, and no secrets.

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

async fn body(response: Response) -> (StatusCode, HeaderMapLite, Vec<u8>) {
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .expect("body")
        .to_vec();
    (
        status,
        HeaderMapLite {
            content_type,
            disposition,
        },
        bytes,
    )
}

struct HeaderMapLite {
    content_type: String,
    disposition: String,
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

async fn trade(state: &AppState, session: &str, notes: &str) -> String {
    let body = json!({
        "accountId": "acc",
        "symbol": "EURUSD",
        "tickSize": 0.0001,
        "tickValue": 10.0,
        "contractSize": 100_000.0,
        "fills": [
            { "ts": 1_700_000_000, "kind": "entry", "side": "buy", "price": 1.1, "lots": 1.0 },
            { "ts": 1_700_100_000, "kind": "exit", "side": "sell", "price": 1.12, "lots": 1.0 },
        ],
        "tags": ["A+", "Breakout"],
        "setup": "Breakout",
        "rating": 4,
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
    if response.status() != StatusCode::CREATED {
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
        panic!("trade: {status} {}", String::from_utf8_lossy(&bytes));
    }
    let created = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let created: Value = serde_json::from_slice(&created).expect("json");
    let id = created["trade"]["id"].as_str().unwrap().to_owned();
    let response = call(
        state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{id}/notes"),
            Some(json!({ "bodyMd": notes }).to_string().into_bytes()),
            Some(session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    id
}

#[tokio::test]
async fn the_zip_holds_the_markdown_the_assets_and_no_secrets() {
    let root = std::env::temp_dir().join(format!("ocd-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("attachments/2023/11")).expect("dirs");
    std::fs::write(root.join("attachments/2023/11/shot.png"), b"\x89PNG fake").expect("png");
    std::env::set_var("OCD_DATA_DIR", &root);

    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    sqlx::query("INSERT INTO secrets (id, nonce, ciphertext, created_at) VALUES ('sec-1', x'00', 'TOPSECRET-CREDENTIAL', 1)")
        .execute(&state.pool)
        .await
        .expect("secret");
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         secret_id, trading_enabled, created_at) VALUES ('acc', 'Practice', 'oanda', 'demo', \
         'Prop', '[]', '', 'sec-1', 1, 1)",
    )
    .execute(&state.pool)
    .await
    .expect("account");
    // The PIN hash lives per user in `trading_pins` since 69.11; the export must
    // still omit it.
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO trading_pins (user_id, pin_hash, updated_at) VALUES (?, 'PIN-HASH-MARKER', 1)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("pin");

    let id = trade(&state, &session, "Waited for the retest.\n").await;
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, tf, taken_at, mime, bytes, caption, \
         pinned, fidelity) VALUES ('a1', ?, 'upload', 'attachments/2023/11/shot.png', NULL, \
         1_700_000_000, 'image/png', 9, NULL, 0, 'full')",
    )
    .bind(&id)
    .execute(&state.pool)
    .await
    .expect("attachment");

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(
                json!({ "format": "obsidian", "filters": {} })
                    .to_string()
                    .into_bytes(),
            ),
            Some(&session),
        ),
    )
    .await;
    let (status, headers, bytes) = body(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.content_type, "application/zip");
    assert!(headers.disposition.contains("journal-obsidian.zip"));
    assert_eq!(&bytes[..4], b"PK\x03\x04");

    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("index.md"));
    assert!(text.contains("assets/shot.png"));
    assert!(text.contains("Waited for the retest."));
    assert!(text.contains("A+"));
    assert!(text.contains("EURUSD"));
    assert!(text.contains("![[assets/shot.png]]"));
    // The step's security check: zero hits for either marker.
    assert!(!text.contains("TOPSECRET-CREDENTIAL"));
    assert!(!text.contains("PIN-HASH-MARKER"));

    std::env::remove_var("OCD_DATA_DIR");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn csv_is_one_flat_file_and_honours_the_filters() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, tags, policy_note, \
         created_at) VALUES ('acc', 'Practice', 'oanda', 'demo', 'Prop', '[]', '', 1)",
    )
    .execute(&state.pool)
    .await
    .expect("account");
    trade(&state, &session, "note").await;

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(
                json!({ "format": "csv", "filters": { "symbol": "EURUSD" } })
                    .to_string()
                    .into_bytes(),
            ),
            Some(&session),
        ),
    )
    .await;
    let (status, headers, bytes) = body(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.content_type, "application/zip");
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("journal.csv"));
    assert!(text.contains("id,account,symbol,side,opened,closed"));
    assert!(text.contains("acc,EURUSD,buy"));
    assert!(text.contains("A+; Breakout"));

    // A filter that matches nothing still produces the header, no rows.
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(
                json!({ "format": "csv", "filters": { "symbol": "NOPE" } })
                    .to_string()
                    .into_bytes(),
            ),
            Some(&session),
        ),
    )
    .await;
    let (_, _, bytes) = body(response).await;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("journal.csv"));
    assert!(!text.contains("EURUSD,buy"));
}

#[tokio::test]
async fn an_unknown_format_is_a_client_error() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/journal/export",
            Some(json!({ "format": "pdf" }).to_string().into_bytes()),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

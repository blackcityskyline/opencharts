//! 39.4 — one audit row per security action, redacted, append-only.
//!
//! The unit test in `audit.rs` covers the redactor; this file proves the
//! wiring: each action writes exactly one row, `GET /api/audit` is newest
//! first, the table has no write route, and no source line updates or deletes
//! an audit row.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: Method, uri: &str, body: Option<Value>, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(token) = token {
        builder = builder.header(header::COOKIE, format!("ocd_session={token}"));
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({"password": "secret"})),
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
        .expect("cookie")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

#[tokio::test]
async fn every_action_writes_exactly_one_row_and_none_carries_a_credential() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret")
        .with_secrets(Some(Arc::new(SecretStore::for_tests([2_u8; 32], pool))));
    let session = login(&state).await;

    let pin = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(pin.status(), StatusCode::OK);

    let created = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "Audited",
                    "platform": "ctrader",
                    "mode": "demo",
                    "credential": "pw-must-not-land-in-audit",
                })),
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().expect("id").to_owned();

    let patched = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"tradingEnabled": true})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK);

    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK);

    assert_eq!(
        call(
            &state,
            request(Method::POST, "/api/trading/lock", None, Some(&session))
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(
            &state,
            request(Method::POST, "/api/trading/kill", None, Some(&session))
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(
            &state,
            request(
                Method::DELETE,
                &format!("/api/accounts/{id}"),
                None,
                Some(&session)
            )
        )
        .await
        .status(),
        StatusCode::OK
    );

    // Exactly one row per action.
    let rows: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT actor, action, account_id, detail_json, result FROM audit ORDER BY id",
    )
    .fetch_all(&state.pool)
    .await
    .expect("audit rows");
    let actions: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
    assert_eq!(
        actions,
        vec![
            "trading.pin",
            "account.create",
            "account.update",
            "trading.unlock",
            "trading.lock",
            "trading.kill",
            "account.delete",
        ]
    );
    assert!(rows.iter().all(|row| row.0 == "session"), "actor");
    assert!(rows.iter().all(|row| row.4 == "ok"), "result");
    assert_eq!(rows[1].2.as_deref(), Some(id.as_str()));
    let all = rows
        .iter()
        .map(|row| row.3.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !all.contains("pw-must-not-land-in-audit"),
        "audit detail leaked the credential: {all}"
    );
    assert!(
        !all.to_ascii_lowercase().contains("password"),
        "audit detail kept a password-shaped key: {all}"
    );

    // Newest first, and no write route on the table.
    let listed = body(
        call(
            &state,
            request(Method::GET, "/api/audit?limit=3", None, Some(&session)),
        )
        .await,
    )
    .await;
    let listed = listed.as_array().expect("array");
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0]["action"], "account.delete");
    assert_eq!(listed[1]["action"], "trading.kill");

    for method in [Method::POST, Method::PATCH, Method::DELETE] {
        let response = call(
            &state,
            request(
                method.clone(),
                "/api/audit",
                Some(json!({})),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} /api/audit"
        );
    }
}

/// A source scan is blunt on purpose: it catches the statement even if a
/// future handler hides it behind a helper.
#[test]
fn nothing_in_the_source_updates_or_deletes_the_audit_table() {
    fn rust_files(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                rust_files(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }

    let mut files = Vec::new();
    rust_files(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    for path in files {
        let text = std::fs::read_to_string(&path).expect("read file");
        let lower = text.to_ascii_lowercase();
        for forbidden in ["update audit", "delete from audit", "audit set"] {
            assert!(
                !lower.contains(forbidden),
                "{forbidden:?} found in {}",
                path.display()
            );
        }
    }
}

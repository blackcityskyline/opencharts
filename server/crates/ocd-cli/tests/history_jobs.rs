//! 65.3a — `ocd-cli history jobs` speaks the `/api/history/jobs` REST routes.

use std::{
    process::Command,
    sync::{Arc, Mutex},
};

use axum::{
    body::to_bytes, extract::Request, http::StatusCode, response::IntoResponse, Json, Router,
};
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(String, String, Value)>>>);

async fn fake(
    axum::extract::State(seen): axum::extract::State<Seen>,
    request: Request,
) -> impl IntoResponse {
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let bytes = to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap_or_default();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    seen.0
        .lock()
        .expect("seen")
        .push((method.clone(), path.clone(), body));
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "method": method, "path": path })),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn history_jobs_commands_call_the_rest_routes() {
    let seen = Seen::default();
    let app = Router::new().fallback(fake).with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ocd-cli"))
            .args(args)
            .env("OCD_CLI_URL", &url)
            .env("OCD_CLI_TOKEN", "test-token")
            .output()
            .expect("run ocd-cli");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let (ok, stdout, stderr) = run(&["history", "jobs", "list"]);
    assert!(ok, "{stderr}");
    let printed: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(printed["path"], "/api/history/jobs");

    let (ok, _, stderr) = run(&[
        "history",
        "jobs",
        "dry-run",
        "--source",
        "fixture",
        "--symbol",
        "EURUSD",
        "--from",
        "2024-01-01",
        "--to",
        "2024-01-02",
    ]);
    assert!(ok, "{stderr}");

    let (ok, _, stderr) = run(&["history", "jobs", "start", "hj1"]);
    assert!(ok, "{stderr}");

    let calls = seen.0.lock().expect("seen").clone();
    assert_eq!(calls[0].0, "GET");
    assert_eq!(calls[0].1, "/api/history/jobs");
    assert_eq!(calls[1].0, "POST");
    assert_eq!(calls[1].1, "/api/history/jobs");
    assert_eq!(calls[1].2["source"], "fixture");
    assert_eq!(calls[1].2["symbol"], "EURUSD");
    assert_eq!(calls[1].2["dryRun"], true);
    assert_eq!(calls[2].1, "/api/history/jobs/hj1/start");
}

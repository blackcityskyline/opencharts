use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use ocd::{app, db, AppState};
use tower::ServiceExt;

#[tokio::test]
async fn health_reports_ok_and_version() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let response = app(state)
        .oneshot(
            Request::get("/api/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("router");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024).await.expect("body");
    let json: serde_json::Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(json["ok"], true);
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
}

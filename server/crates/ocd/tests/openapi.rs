use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use ocd::{app, db, AppState};
use tower::ServiceExt;

#[tokio::test]
async fn openapi_is_served_without_a_session() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let response = app(state)
        .oneshot(
            Request::get("/api/openapi.json")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("router");

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    let doc: serde_json::Value = serde_json::from_slice(&body).expect("json");

    assert_eq!(doc["openapi"], "3.1.0");
    for path in [
        "/api/health",
        "/api/symbols",
        "/api/trading/orders",
        "/api/journal/trades/{id}",
        "/api/stats/range",
        "/api/openapi.json",
    ] {
        assert!(
            doc["paths"].get(path).is_some(),
            "{path} is missing from the served document"
        );
    }
    assert_eq!(
        doc["paths"]["/api/symbols"]["get"]["x-ocd-scope"], "read",
        "read routes are tagged with the scope the middleware enforces"
    );
    assert!(
        doc["paths"]["/api/trading/drafts/{id}/confirm"]["post"]
            .get("requestBody")
            .is_some(),
        "draft confirm accepts an optional confirmUnknown body"
    );
}

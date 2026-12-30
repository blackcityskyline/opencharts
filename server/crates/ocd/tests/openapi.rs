use std::collections::HashSet;

use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
};
use ocd::{api_tokens, app, db, openapi, openapi::Access, AppState};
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
    for (path, code) in [
        ("/api/trading/unlock", "wrong_pin"),
        ("/api/trading/pin", "wrong_pin"),
        ("/api/account/password", "wrong_password"),
    ] {
        let description = doc["paths"][path]["post"]["responses"]["403"]["description"]
            .as_str()
            .expect("403 description");
        assert!(
            description.contains(code),
            "{path} 403 must name {code}: {description}"
        );
    }
}

#[tokio::test]
async fn served_openapi_is_byte_identical_to_golden() {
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
    let body = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    let golden: &[u8] = include_bytes!("golden/openapi.json");
    assert!(
        body.as_ref() == golden,
        "served OpenAPI output differs from tests/golden/openapi.json ({} vs {} bytes)",
        body.len(),
        golden.len()
    );
}

#[test]
fn route_table_shape_has_no_missing_fields_or_duplicates() {
    let mut seen = HashSet::new();
    let mut routes = openapi::protected_routes();
    routes.extend(openapi::public_routes());
    for route in routes {
        let full = if route.public {
            route.path.to_owned()
        } else {
            format!("/api{}", route.path)
        };
        assert!(route.path.starts_with('/'), "{full} has a relative path");
        assert!(
            matches!(
                route.method,
                Method::GET | Method::POST | Method::PUT | Method::PATCH | Method::DELETE
            ),
            "{} {full} has an unexpected method",
            route.method
        );
        assert!(
            !route.summary.is_empty(),
            "{} {full} has no summary",
            route.method
        );
        assert!(
            seen.insert((route.method.clone(), full.clone())),
            "duplicate {} {full}",
            route.method
        );
        if route.public {
            assert!(
                matches!(route.access, Access::Public | Access::Admitted),
                "{} {full} has a protected access class on the public mount",
                route.method
            );
            assert!(
                matches!(route.scope, "none" | "per-tool"),
                "{} {full} has an unknown capability scope `{}`",
                route.method,
                route.scope
            );
        } else {
            assert!(
                matches!(
                    route.access,
                    Access::OwnerSession | Access::OwnerOnly | Access::Admitted
                ),
                "{} {full} has no protected access class",
                route.method
            );
            assert_eq!(
                route.scope,
                api_tokens::required_scope(&route.method, route.path),
                "{} {full} capability scope differs from the middleware",
                route.method
            );
            assert!(
                matches!(
                    route.scope,
                    "read" | "journal" | "journal:read" | "trade" | "admin"
                ),
                "{} {full} has an unknown capability scope `{}`",
                route.method,
                route.scope
            );
        }
    }
}

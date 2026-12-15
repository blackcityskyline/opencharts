//! Synced settings documents (69.4, design tests 3 and 6): `rev` and the 409
//! `stale_rev` path, the size cap, namespace validation, and per-user scope.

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

async fn body_of(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json body")
}

async fn login(state: &AppState, name: &str, password: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "name": name, "password": password })),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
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

async fn put(state: &AppState, token: &str, ns: &str, body: Value) -> (StatusCode, Value) {
    let response = call(
        state,
        request(
            Method::PUT,
            &format!("/api/settings/{ns}"),
            Some(body),
            Some(token),
        ),
    )
    .await;
    let status = response.status();
    (status, body_of(response).await)
}

#[tokio::test]
async fn rev_conflicts_and_the_size_cap() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    // Create: rev 1, round-trips through GET.
    let (status, created) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "cols": [1, 2] }, "baseRev": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["rev"], 1);
    let got = call(
        &state,
        request(Method::GET, "/api/settings/layout", None, Some(&token)),
    )
    .await;
    assert_eq!(got.status(), StatusCode::OK);
    let got = body_of(got).await;
    assert_eq!(got["rev"], 1);
    assert_eq!(got["doc"], json!({ "cols": [1, 2] }));

    // A write against the read rev lands; a stale one is refused with 409 and
    // the current document, so the client can merge per key.
    let (status, _) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "cols": [1, 2, 3] }, "baseRev": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, stale) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "cols": [9] }, "baseRev": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(stale["error"]["code"], "stale_rev");
    assert_eq!(stale["rev"], 2);
    assert_eq!(stale["doc"], json!({ "cols": [1, 2, 3] }));

    // Deleting tombstones: GET 404s, and a revive continues the rev sequence
    // instead of restarting at 1 (a stale writer must still lose).
    let deleted = call(
        &state,
        request(
            Method::DELETE,
            "/api/settings/layout?baseRev=2",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    assert_eq!(body_of(deleted).await["rev"], 3);
    let gone = call(
        &state,
        request(Method::GET, "/api/settings/layout", None, Some(&token)),
    )
    .await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let (status, stale) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "cols": [1] }, "baseRev": 2 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(stale["rev"], 3);
    assert_eq!(stale["doc"], Value::Null);
    let (status, revived) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "cols": [4] }, "baseRev": 3 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revived["rev"], 4);

    // The cap: a document over 256 KiB is refused before it is stored, and
    // one exactly at it passes.
    let big = json!({ "doc": "x".repeat(ocd::settings::MAX_DOC_BYTES), "baseRev": 4 });
    let (status, refused) = put(&state, &token, "layout", big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(refused["error"]["code"], "too_large");
    let exact = "x".repeat(ocd::settings::MAX_DOC_BYTES - 2);
    let (status, at_cap) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": exact, "baseRev": 4 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{at_cap}");
    assert_eq!(at_cap["rev"], 5);

    // A secret-shaped field is refused by name (design test 6): credentials
    // live in the encrypted store, never in a synced document.
    let (status, refused) = put(
        &state,
        &token,
        "layout",
        json!({ "doc": { "apiToken": "deadbeef" }, "baseRev": 5 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(refused["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("secret"));

    // A stale delete is a 409 too, and a second delete of the same namespace
    // is a 404 (the kv precedent the client retries against).
    let stale_delete = call(
        &state,
        request(
            Method::DELETE,
            "/api/settings/layout?baseRev=4",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(stale_delete.status(), StatusCode::CONFLICT);
    let stale_body = body_of(stale_delete).await;
    assert_eq!(stale_body["error"]["code"], "stale_rev");
    assert_eq!(stale_body["ns"], "layout");
    let deleted = call(
        &state,
        request(
            Method::DELETE,
            "/api/settings/layout?baseRev=5",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    let again = call(
        &state,
        request(
            Method::DELETE,
            "/api/settings/layout?baseRev=6",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);

    // A write against a namespace that never existed conflicts at rev 0 with
    // no document, so a client learns it must create without a base.
    let (status, missing) = put(
        &state,
        &token,
        "brandnew",
        json!({ "doc": {}, "baseRev": 3 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(missing["rev"], 0);
    assert_eq!(missing["doc"], Value::Null);

    // Namespace rules.
    // Exactly 32 characters is a legal namespace.
    let (status, _) = put(
        &state,
        &token,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        json!({ "doc": {} }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for ns in [
        "Layout",
        "1layout",
        "this_namespace_name_is_far_too_long_for_the_cap",
        "with%20space",
        "-leading",
        "_leading",
    ] {
        let uri = format!("/api/settings/{ns}");
        let response = call(&state, request(Method::GET, &uri, None, Some(&token))).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{ns}");
    }
}

#[tokio::test]
async fn documents_are_the_callers_only() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;

    let (status, _) = put(&state, &owner, "theme", json!({ "doc": { "dark": true } })).await;
    assert_eq!(status, StatusCode::OK);

    // The second user neither reads nor overwrites the first's namespace.
    let got = call(
        &state,
        request(Method::GET, "/api/settings/theme", None, Some(&second)),
    )
    .await;
    assert_eq!(got.status(), StatusCode::NOT_FOUND);
    let list = call(
        &state,
        request(Method::GET, "/api/settings", None, Some(&second)),
    )
    .await;
    assert_eq!(body_of(list).await, json!([]));
    let (status, own) = put(
        &state,
        &second,
        "theme",
        json!({ "doc": { "dark": false } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(own["rev"], 1);

    // The owner's list carries his namespace and revision, tombstones aside.
    let list = call(
        &state,
        request(Method::GET, "/api/settings", None, Some(&owner)),
    )
    .await;
    assert_eq!(body_of(list).await, json!([{ "ns": "theme", "rev": 1 }]));

    // And the owner's document is untouched by the second user's write.
    let got = call(
        &state,
        request(Method::GET, "/api/settings/theme", None, Some(&owner)),
    )
    .await;
    assert_eq!(body_of(got).await["doc"], json!({ "dark": true }));
}

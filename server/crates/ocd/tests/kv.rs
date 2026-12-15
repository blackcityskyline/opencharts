use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState, ServerEvent};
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

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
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

async fn json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

async fn put(state: &AppState, token: &str, key: &str, body: Value) -> Response {
    call(
        state,
        request(
            Method::PUT,
            &format!("/api/kv/{key}"),
            Some(body),
            Some(token),
        ),
    )
    .await
}

async fn delete(state: &AppState, token: &str, key: &str, body: Option<Value>) -> Response {
    call(
        state,
        request(Method::DELETE, &format!("/api/kv/{key}"), body, Some(token)),
    )
    .await
}

async fn state() -> AppState {
    AppState::new(db::open_memory().await.expect("db"), "secret")
}

#[tokio::test]
async fn writes_increment_rev_and_read_back_the_value() {
    let state = state().await;
    let token = login(&state).await;

    let created = put(
        &state,
        &token,
        "oc_drawings_EUR_USD",
        json!({"value": "[]"}),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK);
    assert_eq!(json(created).await["rev"], 1);

    let updated = put(
        &state,
        &token,
        "oc_drawings_EUR_USD",
        json!({"value": "[1]", "baseRev": 1}),
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(json(updated).await["rev"], 2);

    let read = call(
        &state,
        request(
            Method::GET,
            "/api/kv/oc_drawings_EUR_USD",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    let body = json(read).await;
    assert_eq!(body["value"], "[1]");
    assert_eq!(body["rev"], 2);
    assert!(body["updatedAt"].is_number());
}

#[tokio::test]
async fn stale_base_rev_returns_409_with_the_current_record() {
    let state = state().await;
    let token = login(&state).await;
    put(&state, &token, "oc_x", json!({"value": "one"})).await;
    put(
        &state,
        &token,
        "oc_x",
        json!({"value": "two", "baseRev": 1}),
    )
    .await;

    let stale = put(
        &state,
        &token,
        "oc_x",
        json!({"value": "three", "baseRev": 1}),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body = json(stale).await;
    assert_eq!(body["error"]["code"], "conflict");
    assert_eq!(body["current"]["value"], "two");
    assert_eq!(body["current"]["rev"], 2);
}

#[tokio::test]
async fn prefix_listing_matches_the_prefix_verbatim() {
    let state = state().await;
    let token = login(&state).await;
    for key in ["oc_a", "oc_b", "ocX", "zeta"] {
        assert_eq!(
            put(&state, &token, key, json!({"value": "v"}))
                .await
                .status(),
            StatusCode::OK
        );
    }

    let listed = call(
        &state,
        request(Method::GET, "/api/kv?prefix=oc_", None, Some(&token)),
    )
    .await;
    assert_eq!(listed.status(), StatusCode::OK);
    let body = json(listed).await;
    let keys: Vec<&str> = body
        .as_array()
        .expect("array")
        .iter()
        .map(|row| row["key"].as_str().expect("key"))
        .collect();
    assert_eq!(keys, ["oc_a", "oc_b"]);
}

#[tokio::test]
async fn delete_removes_the_key() {
    let state = state().await;
    let token = login(&state).await;
    put(&state, &token, "oc_tmp", json!({"value": "v"})).await;

    let deleted = call(
        &state,
        request(Method::DELETE, "/api/kv/oc_tmp", None, Some(&token)),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

    let read = call(
        &state,
        request(Method::GET, "/api/kv/oc_tmp", None, Some(&token)),
    )
    .await;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_and_recreate_keep_the_rev_moving_forward() {
    let state = state().await;
    let token = login(&state).await;
    assert_eq!(
        json(put(&state, &token, "oc_tmp", json!({"value": "one"})).await).await["rev"],
        1
    );

    assert_eq!(
        delete(&state, &token, "oc_tmp", None).await.status(),
        StatusCode::NO_CONTENT
    );
    let read = call(
        &state,
        request(Method::GET, "/api/kv/oc_tmp", None, Some(&token)),
    )
    .await;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
    // The tombstone is not listed either.
    let listed = call(
        &state,
        request(Method::GET, "/api/kv?prefix=oc_", None, Some(&token)),
    )
    .await;
    assert_eq!(json(listed).await, json!([]));

    // A recreate continues from the tombstone's rev, never from 1 again.
    let recreated = put(
        &state,
        &token,
        "oc_tmp",
        json!({"value": "two", "baseRev": 2}),
    )
    .await;
    assert_eq!(recreated.status(), StatusCode::OK);
    assert_eq!(json(recreated).await["rev"], 3);

    let read = call(
        &state,
        request(Method::GET, "/api/kv/oc_tmp", None, Some(&token)),
    )
    .await;
    let body = json(read).await;
    assert_eq!(body["value"], "two");
    assert_eq!(body["rev"], 3);
}

#[tokio::test]
async fn delete_with_a_stale_base_rev_returns_409() {
    let state = state().await;
    let token = login(&state).await;
    put(&state, &token, "oc_tmp", json!({"value": "one"})).await;
    put(
        &state,
        &token,
        "oc_tmp",
        json!({"value": "two", "baseRev": 1}),
    )
    .await;

    let stale = delete(&state, &token, "oc_tmp", Some(json!({"baseRev": 1}))).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body = json(stale).await;
    assert_eq!(body["current"]["value"], "two");
    assert_eq!(body["current"]["rev"], 2);

    assert_eq!(
        delete(&state, &token, "oc_tmp", Some(json!({"baseRev": 2})))
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete(&state, &token, "oc_tmp", None).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_delete_event_carries_the_tombstone_rev() {
    let state = state().await;
    let token = login(&state).await;
    put(&state, &token, "oc_tmp", json!({"value": "one"})).await;
    let mut events = state.subscribe();

    delete(&state, &token, "oc_tmp", None).await;

    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
            .await
            .expect("event in time")
            .expect("channel open");
        if let ServerEvent::Kv { key, rev, .. } = event {
            if key == "oc_tmp" {
                assert_eq!(rev, 2);
                break;
            }
        }
    }
}

#[tokio::test]
async fn a_put_on_a_tombstoned_key_reports_no_current_value() {
    let state = state().await;
    let token = login(&state).await;
    put(&state, &token, "oc_tmp", json!({"value": "one"})).await;
    assert_eq!(
        delete(&state, &token, "oc_tmp", None).await.status(),
        StatusCode::NO_CONTENT
    );

    // Stale baseRev from before the delete: the key is gone, so there is
    // nothing to merge with and the client must create from scratch.
    let response = put(
        &state,
        &token,
        "oc_tmp",
        json!({"value": "two", "baseRev": 1}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json(response).await;
    assert!(body["current"].is_null(), "current must be null: {body}");

    let captured: Value =
        serde_json::from_str(include_str!("../../../fixtures/kv-tombstone-409.json"))
            .expect("fixture parses");
    assert_eq!(body, captured);
}

#[tokio::test]
async fn kv_requires_a_session() {
    let state = state().await;
    let response = call(&state, request(Method::GET, "/api/kv", None, None)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn keys_with_a_colon_and_a_dot_round_trip() {
    // Crypto drawing keys: `oc_drawings_<venue>:<SYMBOL>[.P]`.
    let state = state().await;
    let token = login(&state).await;
    let key = "oc_drawings_binance:BTCUSDT.P";

    let created = put(&state, &token, key, json!({"value": "[]"})).await;
    assert_eq!(created.status(), StatusCode::OK);
    assert_eq!(json(created).await["rev"], 1);

    let read = call(
        &state,
        request(Method::GET, &format!("/api/kv/{key}"), None, Some(&token)),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(json(read).await["value"], "[]");
}

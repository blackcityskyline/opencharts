//! One script model on the server (ROADMAP 73.1): script rows with numbered
//! versions, stale-save refusal, per-user scope, the size cap, pruning that
//! keeps named and applied versions, and a one-time import of `oc_scripts`.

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

fn bearer_request(method: Method, uri: &str, body: Option<Value>, token: &str) -> Request<Body> {
    let mut request = request(method, uri, body, None);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}")
            .parse()
            .expect("authorization header"),
    );
    request
}

fn session_and_trading_request(
    method: Method,
    uri: &str,
    body: Option<Value>,
    session: &str,
    trading: &str,
) -> Request<Body> {
    let mut request = request(method, uri, body, None);
    request.headers_mut().insert(
        header::COOKIE,
        format!("ocd_session={session}; ocd_trading={trading}")
            .parse()
            .expect("cookies"),
    );
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn body_of(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("body");
    if bytes.is_empty() {
        return Value::Null;
    }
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
    assert_eq!(response.status(), StatusCode::OK, "login as {name}");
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

async fn script_call(
    state: &AppState,
    token: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let response = call(state, request(method, uri, body, Some(token))).await;
    let status = response.status();
    (status, body_of(response).await)
}

async fn create_script(state: &AppState, token: &str, name: &str, source: &str) -> Value {
    let (status, body) = script_call(
        state,
        token,
        Method::POST,
        "/api/scripts",
        Some(json!({ "name": name, "kind": "indicator", "source": source })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn versions_ignore_identical_saves_and_refuse_a_stale_parent() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    let created = create_script(&state, &token, "EMA cross", "const a = 1;").await;
    let id = created["id"].as_str().expect("id").to_owned();
    assert_eq!(created["versions"][0]["number"], 1);
    assert_eq!(created["versions"][0]["author"], "owner");
    assert_eq!(created["versions"][0]["parent"], Value::Null);
    assert!(created["versions"][0]["sha256"]
        .as_str()
        .is_some_and(|hash| hash.len() == 64));

    // Identical text makes no version: the latest number stays 1.
    let identical = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "const a = 1;", "parent": 1 })),
    )
    .await;
    assert_eq!(identical.0, StatusCode::OK, "{}", identical.1);
    assert_eq!(identical.1["created"], false);
    assert_eq!(identical.1["version"]["number"], 1);

    // Two saves from the same parent: the first lands, the second is 409
    // with the current version and never overwrites it.
    let first = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "const a = 2;", "parent": 1 })),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first.1["created"], true);
    assert_eq!(first.1["version"]["number"], 2);
    assert_eq!(first.1["version"]["parent"], 1);

    let stale = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "const a = 3;", "parent": 1 })),
    )
    .await;
    assert_eq!(stale.0, StatusCode::CONFLICT, "{}", stale.1);
    assert_eq!(stale.1["error"]["code"], "stale_version");
    assert_eq!(stale.1["currentVersion"], 2);

    let got = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(got.0, StatusCode::OK);
    let versions = got.1["versions"].as_array().expect("versions");
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[1]["source"], "const a = 2;");
}

#[tokio::test]
async fn restore_adds_a_version_and_rename_and_delete_work() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    let created = create_script(&state, &token, "First", "v1").await;
    let id = created["id"].as_str().expect("id").to_owned();
    let saved = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "v2", "parent": 1 })),
    )
    .await;
    assert_eq!(saved.0, StatusCode::OK);

    let restored = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/restore"),
        Some(json!({ "number": 1 })),
    )
    .await;
    assert_eq!(restored.0, StatusCode::OK, "{}", restored.1);
    assert_eq!(restored.1["version"]["number"], 3);
    assert_eq!(restored.1["version"]["source"], "v1");
    assert_eq!(restored.1["version"]["parent"], 2);

    let got = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(got.1["versions"].as_array().expect("versions").len(), 3);
    assert_eq!(got.1["appliedVersion"], 1);

    let renamed = script_call(
        &state,
        &token,
        Method::PATCH,
        &format!("/api/scripts/{id}"),
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(renamed.0, StatusCode::OK, "{}", renamed.1);
    assert_eq!(renamed.1["name"], "Renamed");

    let list = script_call(&state, &token, Method::GET, "/api/scripts", None).await;
    assert_eq!(list.0, StatusCode::OK);
    assert_eq!(list.1.as_array().expect("scripts").len(), 1);
    assert_eq!(list.1[0]["name"], "Renamed");

    let deleted = script_call(
        &state,
        &token,
        Method::DELETE,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.0, StatusCode::OK, "{}", deleted.1);
    let missing = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn user_b_cannot_read_or_write_user_a_script() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let created = create_script(&state, &owner, "Private", "owner-secret").await;
    let id = created["id"].as_str().expect("id").to_owned();

    let second = login(&state, "second", "pw2").await;
    let list = script_call(&state, &second, Method::GET, "/api/scripts", None).await;
    assert_eq!(list.0, StatusCode::OK);
    assert_eq!(list.1.as_array().expect("scripts").len(), 0);

    for (method, uri, body) in [
        (Method::GET, format!("/api/scripts/{id}"), None),
        (
            Method::POST,
            format!("/api/scripts/{id}/versions"),
            Some(json!({ "source": "hijack", "parent": 1 })),
        ),
        (
            Method::POST,
            format!("/api/scripts/{id}/restore"),
            Some(json!({ "number": 1 })),
        ),
        (
            Method::PATCH,
            format!("/api/scripts/{id}"),
            Some(json!({ "name": "Stolen" })),
        ),
        (
            Method::PATCH,
            format!("/api/scripts/{id}/versions/1"),
            Some(json!({ "label": "stolen" })),
        ),
        (Method::DELETE, format!("/api/scripts/{id}"), None),
    ] {
        let response = script_call(&state, &second, method.clone(), &uri, body).await;
        assert_eq!(
            response.0,
            StatusCode::NOT_FOUND,
            "{method} {uri} reached user A's script: {}",
            response.1
        );
    }
    let owner_view = script_call(
        &state,
        &owner,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(owner_view.1["name"], "Private");
    assert_eq!(
        owner_view.1["versions"].as_array().expect("versions").len(),
        1
    );
}

#[tokio::test]
async fn oc_scripts_is_imported_once_as_version_one() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    let legacy = json!([
        { "id": "ema-cross", "name": "EMA Cross", "source": "indicator({});" }
    ]);
    let put = script_call(
        &state,
        &token,
        Method::PUT,
        "/api/kv/oc_scripts",
        Some(json!({ "value": legacy.to_string() })),
    )
    .await;
    assert_eq!(put.0, StatusCode::OK, "{}", put.1);

    let first = script_call(&state, &token, Method::GET, "/api/scripts", None).await;
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    let rows = first.1.as_array().expect("scripts");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "ema-cross");
    let id = rows[0]["id"].as_str().expect("id").to_owned();
    let detail = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    let versions = detail.1["versions"].as_array().expect("versions");
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0]["number"], 1);
    assert_eq!(versions[0]["author"], "import");

    // A changed kv value is ignored after the one-time import.
    let changed = json!([
        { "id": "second", "name": "Second", "source": "indicator({});" }
    ]);
    let put = script_call(
        &state,
        &token,
        Method::PUT,
        "/api/kv/oc_scripts",
        Some(json!({ "value": changed.to_string() })),
    )
    .await;
    assert_eq!(put.0, StatusCode::OK);
    let again = script_call(&state, &token, Method::GET, "/api/scripts", None).await;
    assert_eq!(again.1.as_array().expect("scripts").len(), 1);
    let detail = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(detail.1["versions"].as_array().expect("versions").len(), 1);
}

#[tokio::test]
async fn the_size_cap_comes_from_settings_and_pruning_keeps_named_and_applied() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    // Default cap is 200 KB.
    let huge = "x".repeat(200 * 1024 + 1);
    let refused = script_call(
        &state,
        &token,
        Method::POST,
        "/api/scripts",
        Some(json!({ "name": "Huge", "kind": "indicator", "source": huge })),
    )
    .await;
    assert_eq!(refused.0, StatusCode::PAYLOAD_TOO_LARGE, "{}", refused.1);

    let settings = script_call(
        &state,
        &token,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(
            json!({ "value": json!({ "scriptMaxBytes": 8, "scriptMaxVersions": 3 }).to_string() }),
        ),
    )
    .await;
    assert_eq!(settings.0, StatusCode::OK, "{}", settings.1);
    let too_big = script_call(
        &state,
        &token,
        Method::POST,
        "/api/scripts",
        Some(json!({ "name": "Big", "kind": "indicator", "source": "123456789" })),
    )
    .await;
    assert_eq!(too_big.0, StatusCode::PAYLOAD_TOO_LARGE, "{}", too_big.1);

    let pruned = script_call(
        &state,
        &token,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(json!({ "value": json!({ "scriptMaxVersions": 3 }).to_string() })),
    )
    .await;
    assert_eq!(pruned.0, StatusCode::OK, "{}", pruned.1);
    let created = create_script(&state, &token, "Pruned", "v1").await;
    let id = created["id"].as_str().expect("id").to_owned();
    for (parent, source) in [(1, "v2"), (2, "v3"), (3, "v4")] {
        let saved = script_call(
            &state,
            &token,
            Method::POST,
            &format!("/api/scripts/{id}/versions"),
            Some(json!({ "source": source, "parent": parent })),
        )
        .await;
        assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);
    }
    // Name version 2 and apply version 3; both survive pruning.
    let labelled = script_call(
        &state,
        &token,
        Method::PATCH,
        &format!("/api/scripts/{id}/versions/2"),
        Some(json!({ "label": "release" })),
    )
    .await;
    assert_eq!(labelled.0, StatusCode::OK, "{}", labelled.1);
    let applied = script_call(
        &state,
        &token,
        Method::PATCH,
        &format!("/api/scripts/{id}"),
        Some(json!({ "appliedVersion": 3 })),
    )
    .await;
    assert_eq!(applied.0, StatusCode::OK, "{}", applied.1);
    let saved = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "v5", "parent": 4 })),
    )
    .await;
    assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);

    let got = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    let numbers: Vec<i64> = got.1["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["number"].as_i64().expect("number"))
        .collect();
    assert_eq!(numbers, vec![2, 3, 4, 5], "{:?}", got);
    let labelled = got.1["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|version| version["number"] == 2)
        .expect("named version kept");
    assert_eq!(labelled["label"], "release");
    assert_eq!(got.1["appliedVersion"], 3);
}

#[tokio::test]
async fn a_save_without_the_parent_version_is_refused() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;
    let created = create_script(&state, &token, "Guarded", "base").await;
    let id = created["id"].as_str().expect("id").to_owned();

    let missing = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "overwrite without a parent" })),
    )
    .await;
    assert_eq!(missing.0, StatusCode::BAD_REQUEST, "{}", missing.1);

    let got = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(got.1["versions"].as_array().expect("versions").len(), 1);
    assert_eq!(got.1["versions"][0]["source"], "base");
}

#[tokio::test]
async fn the_same_legacy_script_id_imports_for_two_users() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;

    for (token, name, source) in [
        (&owner, "Owner copy", "owner source"),
        (&second, "Second copy", "second source"),
    ] {
        let legacy = json!([{ "id": "shared-id", "name": name, "source": source }]);
        let put = script_call(
            &state,
            token,
            Method::PUT,
            "/api/kv/oc_scripts",
            Some(json!({ "value": legacy.to_string() })),
        )
        .await;
        assert_eq!(put.0, StatusCode::OK, "{}", put.1);
    }

    for (token, name, source) in [
        (&owner, "Owner copy", "owner source"),
        (&second, "Second copy", "second source"),
    ] {
        let list = script_call(&state, token, Method::GET, "/api/scripts", None).await;
        assert_eq!(list.0, StatusCode::OK, "{}", list.1);
        assert_eq!(list.1.as_array().expect("scripts").len(), 1);
        assert_eq!(list.1[0]["id"], "shared-id");
        let detail = script_call(&state, token, Method::GET, "/api/scripts/shared-id", None).await;
        assert_eq!(detail.0, StatusCode::OK, "{}", detail.1);
        assert_eq!(detail.1["name"], name);
        assert_eq!(detail.1["versions"][0]["source"], source);
    }
}

#[tokio::test]
async fn restore_respects_the_size_cap_and_patch_is_atomic() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let token = login(&state, "owner", "secret").await;

    let created = create_script(&state, &token, "Capped", "123456789").await;
    let id = created["id"].as_str().expect("id").to_owned();
    let saved = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/versions"),
        Some(json!({ "source": "x", "parent": 1 })),
    )
    .await;
    assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);

    let settings = script_call(
        &state,
        &token,
        Method::PUT,
        "/api/kv/oc_watch",
        Some(json!({ "value": json!({ "scriptMaxBytes": 5 }).to_string() })),
    )
    .await;
    assert_eq!(settings.0, StatusCode::OK, "{}", settings.1);
    let restored = script_call(
        &state,
        &token,
        Method::POST,
        &format!("/api/scripts/{id}/restore"),
        Some(json!({ "number": 1, "parent": 2 })),
    )
    .await;
    assert_eq!(restored.0, StatusCode::PAYLOAD_TOO_LARGE, "{}", restored.1);

    let failed = script_call(
        &state,
        &token,
        Method::PATCH,
        &format!("/api/scripts/{id}"),
        Some(json!({ "name": "Should not stick", "appliedVersion": 99 })),
    )
    .await;
    assert_eq!(failed.0, StatusCode::BAD_REQUEST, "{}", failed.1);
    let got = script_call(
        &state,
        &token,
        Method::GET,
        &format!("/api/scripts/{id}"),
        None,
    )
    .await;
    assert_eq!(got.1["name"], "Capped");
    assert_eq!(got.1["appliedVersion"], 1);
}

#[tokio::test]
async fn versions_saved_by_an_api_token_are_authored_by_the_agent() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool, "secret");
    let session = login(&state, "owner", "secret").await;

    let pinned = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(pinned.status(), StatusCode::OK, "set pin");
    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK, "unlock trading");
    let trading = unlocked
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie pair")
        .strip_prefix("ocd_trading=")
        .expect("trading cookie")
        .to_owned();

    let minted_response = call(
        &state,
        session_and_trading_request(
            Method::POST,
            "/api/api-tokens",
            Some(json!({ "label": "script agent", "scopes": ["read", "journal"] })),
            &session,
            &trading,
        ),
    )
    .await;
    assert_eq!(minted_response.status(), StatusCode::OK, "mint token");
    let minted = body_of(minted_response).await;
    let token = minted["token"].as_str().expect("token").to_owned();
    let token_id = minted["tokenInfo"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    let expected_author = format!("agent:{token_id}");

    let created_response = call(
        &state,
        bearer_request(
            Method::POST,
            "/api/scripts",
            Some(json!({ "name": "Agent script", "kind": "indicator", "source": "v1" })),
            &token,
        ),
    )
    .await;
    let created_status = created_response.status();
    let created = body_of(created_response).await;
    assert_eq!(created_status, StatusCode::OK, "{created}");
    assert_eq!(created["versions"][0]["author"], expected_author);
    let id = created["id"].as_str().expect("id").to_owned();

    let saved_response = call(
        &state,
        bearer_request(
            Method::POST,
            &format!("/api/scripts/{id}/versions"),
            Some(json!({ "source": "v2", "parent": 1 })),
            &token,
        ),
    )
    .await;
    let saved_status = saved_response.status();
    let saved = body_of(saved_response).await;
    assert_eq!(saved_status, StatusCode::OK, "{saved}");
    assert_eq!(saved["version"]["number"], 2);
    assert_eq!(saved["version"]["author"], expected_author);
}

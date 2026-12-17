//! 51.12 — every route is admitted.
//!
//! The route table in `ocd::openapi` classifies each mounted route as public,
//! owner-session or admitted. These tests walk that table through the real
//! router: a route that bypassed `agents::admit` would answer with its handler
//! (or a validation error) instead of the quota refusal, and a route that is
//! not in the table at all fails the table check.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    api_tokens::required_scope,
    db,
    openapi::{self, Access},
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(
    method: &Method,
    uri: &str,
    session: Option<&str>,
    bearer: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method.clone()).uri(uri);
    if let Some(session) = session {
        builder = builder.header(header::COOKIE, format!("ocd_session={session}"));
    }
    if let Some(bearer) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let mut request = builder.body(Body::empty()).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    ocd::app(state.clone())
        .oneshot(request)
        .await
        .expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn login(state: &AppState) -> String {
    let mut login = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"password": "secret"}).to_string()))
        .expect("login");
    login
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    let response = call(state, login).await;
    assert_eq!(response.status(), StatusCode::OK);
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

async fn session_call(
    state: &AppState,
    method: &Method,
    uri: &str,
    session: &str,
    body: Option<Value>,
) -> Response {
    let request = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header(header::COOKIE, format!("ocd_session={session}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("request");
    let mut request = request;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    call(state, request).await
}

/// Unlock trading, because a token is minted only while the owner is unlocked.
async fn unlock(state: &AppState, session: &str) -> String {
    assert_eq!(
        session_call(
            state,
            &Method::POST,
            "/api/trading/pin",
            session,
            Some(json!({"pin": "123456"}))
        )
        .await
        .status(),
        StatusCode::OK
    );
    let response = session_call(
        state,
        &Method::POST,
        "/api/trading/unlock",
        session,
        Some(json!({"pin": "123456"})),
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
        .expect("cookie")
        .strip_prefix("ocd_trading=")
        .expect("cookie name")
        .to_owned()
}

/// One state with an unlocked owner and a token minted with `scopes`.
async fn state_with_token(scopes: Value, daily_quota: i64) -> (AppState, String, String) {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let trading = unlock(&state, &session).await;
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/api-tokens")
        .header(
            header::COOKIE,
            format!("ocd_session={session}; ocd_trading={trading}"),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "label": "walker",
                "scopes": scopes,
                "maxLots": 1.0,
                "symbols": ["EURUSD"],
                "dailyQuota": daily_quota,
            })
            .to_string(),
        ))
        .expect("mint");
    let response = call(&state, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let created = body(response).await;
    let token = created["token"].as_str().expect("token").to_owned();
    let id = created["tokenInfo"]["id"].as_str().expect("id").to_owned();
    (state, token, id)
}

/// A path with `{id}` replaced: the router needs a concrete value.
fn concrete(path: &str) -> String {
    path.replace("{id}", "x")
}

/// The full path the outer router sees.
fn full(route: &openapi::ApiRoute) -> String {
    if route.public {
        route.path.to_owned()
    } else {
        format!("/api{}", route.path)
    }
}

#[tokio::test]
async fn every_route_is_classified_and_mounted() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let protected = openapi::protected_routes();
    let public = openapi::public_routes();
    assert!(!protected.is_empty() && !public.is_empty());

    for route in protected.iter().chain(public.iter()) {
        let path = full(route);
        assert_eq!(
            openapi::access_of(&route.method, &path),
            Some(route.access),
            "{path} is not in the access table"
        );
        if !route.public {
            // The nested router may see the path without `/api`.
            assert_eq!(
                openapi::access_of(&route.method, route.path),
                Some(route.access),
                "{} is not in the relative access table",
                route.path
            );
        }
    }

    // A protected route is mounted: without a cookie or token it answers 401,
    // not 404/405.
    for route in protected {
        let response = call(
            &state,
            request(
                &route.method,
                &format!("/api{}", concrete(route.path)),
                None,
                None,
            ),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{} {} is not guarded",
            route.method,
            route.path
        );
    }
}

#[tokio::test]
async fn an_exhausted_quota_is_refused_on_every_admitted_route() {
    let all = json!(["read", "journal", "trade", "admin", "ui"]);
    let (state, token, _) = state_with_token(all, 1).await;

    // The one allowed call.
    let first = call(&state, request(&Method::GET, "/api/me", None, Some(&token))).await;
    assert_eq!(first.status(), StatusCode::OK);

    for route in openapi::protected_routes() {
        let uri = format!("/api{}", concrete(route.path));
        let response = call(&state, request(&route.method, &uri, None, Some(&token))).await;
        match route.access {
            Access::OwnerSession | Access::OwnerOnly => assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{uri} let a token in"
            ),
            Access::Admitted => {
                assert_eq!(
                    response.status(),
                    StatusCode::TOO_MANY_REQUESTS,
                    "{} {uri} bypassed the quota",
                    route.method
                );
                assert_eq!(body(response).await["error"]["code"], "quota_exhausted");
            }
            Access::Public => unreachable!("public routes are not in the protected list"),
        }
    }
}

#[tokio::test]
async fn a_token_without_trade_is_refused_on_every_money_route() {
    let (state, token, _) = state_with_token(json!(["read", "journal"]), 0).await;
    let mut checked = 0;

    for route in openapi::protected_routes() {
        if route.access != Access::Admitted || required_scope(&route.method, route.path) != "trade"
        {
            continue;
        }
        checked += 1;
        let uri = format!("/api{}", concrete(route.path));
        let response = call(&state, request(&route.method, &uri, None, Some(&token))).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{} {uri} accepted a read token",
            route.method
        );
        assert_eq!(body(response).await["error"]["code"], "scope");
    }

    assert!(checked > 10, "only {checked} money routes were walked");
}

#[tokio::test]
async fn an_owner_session_route_refuses_a_token_even_with_every_scope() {
    let all = json!(["read", "journal", "trade", "admin", "ui"]);
    let (state, token, _) = state_with_token(all, 0).await;
    let mut checked = 0;

    for route in openapi::protected_routes() {
        if !matches!(route.access, Access::OwnerSession | Access::OwnerOnly) {
            continue;
        }
        // axum serves HEAD from the GET handler, so HEAD must be classified
        // too; a `None` lookup there would skip this very check.
        let methods = if route.method == Method::GET {
            vec![Method::GET, Method::HEAD]
        } else {
            vec![route.method.clone()]
        };
        for method in methods {
            checked += 1;
            let uri = format!("/api{}", concrete(route.path));
            let response = call(&state, request(&method, &uri, None, Some(&token))).await;
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{method} {uri} accepted a token"
            );
            if method != Method::HEAD {
                assert_eq!(body(response).await["error"]["code"], "session_required");
            }
        }
    }

    assert!(checked >= 10, "only {checked} owner routes were walked");
}

/// 69.11 (2): the two leftovers that read the whole box through a route. The
/// snapshot is owner-only; the storage aggregate stays a user-scoped route and
/// `user_isolation` proves it reads nothing of another user's. The third, the
/// cTrader feed enumeration, is not a route and is pinned in `ctrader.rs`.
#[tokio::test]
async fn the_backup_routes_are_owner_only_and_storage_stays_user_scoped() {
    // The middleware consults `access_of`, not the table, so ask that: a
    // duplicate table entry would otherwise pass here and lose mid-flight.
    // A snapshot carries every user's rows and the attachments index.
    assert_eq!(
        openapi::access_of(&Method::POST, "/api/admin/backup"),
        Some(Access::OwnerOnly),
        "the backup route must be owner-only"
    );
    assert_eq!(
        openapi::access_of(&Method::GET, "/api/admin/backup/status"),
        Some(Access::OwnerOnly),
        "the backup status must be owner-only"
    );
    // The storage aggregate is a user's own files: the handler scopes it, and
    // `user_isolation` proves it reads nothing of another user's.
    assert_eq!(
        openapi::access_of(&Method::GET, "/api/journal/storage"),
        Some(Access::Admitted),
        "the storage aggregate must stay a user-scoped route"
    );
}

#[tokio::test]
async fn an_encoded_key_cannot_smuggle_an_admin_write_past_the_table() {
    // `require` classifies the raw URI, so `oc%5Fwatch` reads as an ordinary
    // `journal` key there while the handler writes the real `oc_watch` row.
    let (state, token, id) = state_with_token(json!(["read", "journal"]), 0).await;
    for uri in ["/api/kv/oc%5Fwatch", "/api/kv/oc%5Fproxy"] {
        let mut request = request(&Method::PUT, uri, None, Some(&token));
        *request.body_mut() = Body::from(json!({ "value": "{}" }).to_string());
        let response = call(&state, request).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{uri} took an admin write from a journal token"
        );
        assert_eq!(body(response).await["error"]["code"], "session_required");
    }
    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM kv WHERE key IN ('oc_watch', 'oc_proxy')")
            .fetch_one(&state.pool)
            .await
            .expect("kv rows");
    assert_eq!(rows, 0, "nothing was written under the real key");
    let _ = id;
}

#[tokio::test]
async fn a_bad_authorization_header_is_refused_on_every_admitted_route() {
    let (state, token, _) =
        state_with_token(json!(["read", "journal", "trade", "admin", "ui"]), 0).await;
    let session = login(&state).await;
    let mut checked = 0;
    for route in openapi::protected_routes() {
        if route.access != Access::Admitted {
            continue;
        }
        checked += 1;
        let uri = format!("/api{}", concrete(route.path));
        let mut bad = vec![
            vec!["Bearer ".to_owned()],
            vec!["Bearer".to_owned()],
            vec!["Basic dXNlcjpwYXNz".to_owned()],
            vec!["Bearer x".to_owned()],
            vec![format!("Bearer  {token}")],
            vec![format!("Bearer {token}"), format!("Bearer {token}")],
        ];
        // Mixed-case scheme with a valid token is the same call as canonical.
        let canonical = call(
            &state,
            raw(&route.method, &uri, &[format!("Bearer {token}")], None),
        )
        .await
        .status();
        let mixed = call(
            &state,
            raw(&route.method, &uri, &[format!("bEaReR {token}")], None),
        )
        .await
        .status();
        assert_eq!(mixed, canonical, "{} {uri}", route.method);
        assert_ne!(mixed, StatusCode::UNAUTHORIZED, "{} {uri}", route.method);
        bad.push(vec![format!("bEaReR {token}"), format!("bearer {token}")]);

        // A valid session cookie must not rescue a malformed bearer header:
        // that would be a fall-through into another auth path.
        for headers in &bad {
            let values: Vec<&str> = headers.iter().map(String::as_str).collect();
            let response = call(&state, raw(&route.method, &uri, &values, Some(&session))).await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{} {uri} accepted {headers:?}",
                route.method
            );
        }
        // The open-network path is checked after the bearer for a reason: a
        // junk `Authorization` must not fall through and gain owner rights.
        let open = state.clone().with_open_nets("127.0.0.0/8");
        for headers in &bad {
            let values: Vec<&str> = headers.iter().map(String::as_str).collect();
            let response = call(&open, raw(&route.method, &uri, &values, None)).await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "an open network accepted {headers:?} on {uri}"
            );
        }
    }
    assert!(checked > 10, "only {checked} admitted routes were walked");
}

fn raw(
    method: &Method,
    uri: &str,
    authorization: &[impl AsRef<str>],
    session: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method.clone()).uri(uri);
    if let Some(session) = session {
        builder = builder.header(header::COOKIE, format!("ocd_session={session}"));
    }
    for value in authorization {
        builder = builder.header(header::AUTHORIZATION, value.as_ref());
    }
    let mut request = builder.body(Body::empty()).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    request
}

#[tokio::test]
async fn a_policy_refusal_after_admit_leaves_a_row() {
    // The quota slot is taken before the account header is read, so the
    // refusal must be visible: otherwise a spent week of quota has no trace.
    let (state, token, id) = state_with_token(json!(["trade"]), 0).await;
    let response = call(
        &state,
        request(&Method::GET, "/api/trading/state", None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(response).await["error"]["code"], "account_required");

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE actor = ? AND action = 'api.call' AND result = 'refused'",
    )
    .bind(format!("agent:{id}"))
    .fetch_one(&state.pool)
    .await
    .expect("audit rows");
    assert_eq!(rows, 1, "the refusal is in the log");
}

#[tokio::test]
async fn each_admitted_call_writes_one_audit_row() {
    let (state, token, id) = state_with_token(json!(["read"]), 0).await;

    for _ in 0..2 {
        let response = call(&state, request(&Method::GET, "/api/me", None, Some(&token))).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    let rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE actor = ? AND action = 'api.call'")
            .bind(format!("agent:{id}"))
            .fetch_one(&state.pool)
            .await
            .expect("audit rows");
    assert_eq!(rows, 2);
}

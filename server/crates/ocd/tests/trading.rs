//! 39.3 — PIN, unlock token, idle timeout, lockout and the kill switch.

use std::{net::IpAddr, net::SocketAddr};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::post,
    Router,
};
use ocd::{app, auth::AuthInfo, db, trading, AppState};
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

fn cookie(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| {
            let pair = value.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_owned())
        })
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
    cookie(&response, "ocd_session").expect("session cookie")
}

async fn state() -> AppState {
    AppState::new(db::open_memory().await.expect("db"), "secret").with_trading_idle(60)
}

async fn set_pin(state: &AppState, session: &str, pin: &str) -> Response {
    call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": pin})),
            Some(session),
        ),
    )
    .await
}

async fn unlock(state: &AppState, session: &str, pin: &str) -> Response {
    call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({"pin": pin})),
            Some(session),
        ),
    )
    .await
}

async fn trading_state(state: &AppState, session: &str) -> Value {
    trading_state_with(state, session, None).await
}

async fn trading_state_with(state: &AppState, session: &str, unlock: Option<&str>) -> Value {
    let mut request = request(Method::GET, "/api/trading/state", None, Some(session));
    if let Some(token) = unlock {
        request.headers_mut().append(
            header::COOKIE,
            header::HeaderValue::from_str(&format!("{COOKIE}={token}")).expect("cookie"),
        );
    }
    body(call(state, request).await).await
}

/// An account the guard accepts: demo mode, trading enabled.
async fn tradable_account(state: &AppState, session: &str) -> String {
    let created = body(
        call(
            state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Guard", "platform": "fake", "mode": "demo"})),
                Some(session),
            ),
        )
        .await,
    )
    .await;
    let id = created["id"].as_str().expect("account id").to_owned();
    let patched = call(
        state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"tradingEnabled": true})),
            Some(session),
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK);
    id
}

async fn disabled_account(state: &AppState, session: &str) -> String {
    let created = body(
        call(
            state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({"label": "Off", "platform": "fake", "mode": "demo"})),
                Some(session),
            ),
        )
        .await,
    )
    .await;
    created["id"].as_str().expect("account id").to_owned()
}

/// The guard on a dummy route, with a fixed authentication kind injected.
fn guarded(state: AppState, info: AuthInfo) -> Router {
    let resolver = state.clone();
    Router::new()
        .route("/guarded", post(|| async { "traded" }))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            trading::require_trading,
        ))
        .layer(middleware::from_fn(
            move |mut request: Request<Body>, next: Next| {
                let info = info.clone();
                let state = resolver.clone();
                async move {
                    // A real session (and an open-network client) resolves to
                    // the owner in `auth.rs`; the fake here must too, or an
                    // unlock token stored against the owner never matches.
                    let info = match info.user_id() {
                        Some(_) => info,
                        None => info.with_user_id(ocd::users::resolve_owner_id(&state.pool).await),
                    };
                    request.extensions_mut().insert(info);
                    next.run(request).await
                }
            },
        ))
        .with_state(state)
}

async fn guarded_call(
    router: Router,
    unlock: Option<&str>,
    account: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(Method::POST).uri("/guarded");
    if let Some(token) = unlock {
        builder = builder.header(header::COOKIE, format!("{COOKIE}={token}"));
    }
    if let Some(account) = account {
        builder = builder.header("x-ocd-account", account);
    }
    let request = builder.body(Body::empty()).expect("request");
    let response = router.oneshot(request).await.expect("guarded");
    let status = response.status();
    (status, body(response).await)
}

const COOKIE: &str = "ocd_trading";

#[tokio::test]
async fn pin_unlock_and_the_four_conditions_of_a_trading_route() {
    let state = state().await;
    let session = login(&state).await;

    let short = set_pin(&state, &session, "12345").await;
    assert_eq!(short.status(), StatusCode::BAD_REQUEST);
    let set = set_pin(&state, &session, "123456").await;
    assert_eq!(set.status(), StatusCode::OK);
    let current = trading_state(&state, &session).await;
    assert_eq!(current["pinSet"], true);
    assert_eq!(current["unlocked"], false);
    assert_eq!(current["idleSecs"], 60);

    let account = tradable_account(&state, &session).await;
    let off = disabled_account(&state, &session).await;

    // Wrong PIN twice, then the right one.
    assert_eq!(
        unlock(&state, &session, "000000").await.status(),
        StatusCode::UNAUTHORIZED
    );
    let ok = unlock(&state, &session, "123456").await;
    assert_eq!(ok.status(), StatusCode::OK);
    let token = cookie(&ok, COOKIE).expect("unlock cookie");

    // 1. no token: locked.
    let (status, payload) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        None,
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "locked");

    // 2. open network never trades, even with a token.
    let (status, payload) = guarded_call(
        guarded(
            state.clone(),
            AuthInfo::network("198.51.100.3".parse::<IpAddr>().unwrap()),
        ),
        Some(&token),
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "open_network");

    // 3. missing account header.
    let (status, payload) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "account_required");

    // 4. account with trading off.
    let (status, payload) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&token),
        Some(&off),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "account_disabled");

    // All four present: the route runs.
    let (status, _) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&token),
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        trading_state_with(&state, &session, Some(&token)).await["unlocked"],
        true
    );
}

#[tokio::test]
async fn the_kill_switch_works_without_the_pin_and_unlock_resumes() {
    let state = state().await;
    let session = login(&state).await;
    set_pin(&state, &session, "654321").await;
    let account = tradable_account(&state, &session).await;
    let token = cookie(&unlock(&state, &session, "654321").await, COOKIE).expect("token");

    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&session)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK);
    let current = trading_state(&state, &session).await;
    assert_eq!(current["killSwitch"], true);
    assert_eq!(current["unlocked"], false);

    // Every token was revoked.
    let (status, payload) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&token),
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "locked");

    // The PIN holder resumes: unlock clears the switch and issues a fresh token.
    let resumed = unlock(&state, &session, "654321").await;
    assert_eq!(resumed.status(), StatusCode::OK);
    let fresh = cookie(&resumed, COOKIE).expect("token");
    assert_eq!(trading_state(&state, &session).await["killSwitch"], false);
    let (status, _) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&fresh),
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_idle_token_expires() {
    let state = state().await;
    let session = login(&state).await;
    set_pin(&state, &session, "112233").await;
    let account = tradable_account(&state, &session).await;
    let token = cookie(&unlock(&state, &session, "112233").await, COOKIE).expect("token");

    // Fake the clock by moving the last-seen stamp behind the idle window.
    sqlx::query("UPDATE unlock_tokens SET seen_at = seen_at - 61 WHERE token = ?")
        .bind(&token)
        .execute(&state.pool)
        .await
        .expect("backdate");
    let (status, payload) = guarded_call(
        guarded(state.clone(), AuthInfo::session()),
        Some(&token),
        Some(&account),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(payload["error"]["code"], "locked");
    assert_eq!(trading_state(&state, &session).await["unlocked"], false);
}

#[tokio::test]
async fn five_wrong_pins_lock_the_address() {
    let state = state().await;
    let session = login(&state).await;
    set_pin(&state, &session, "999000").await;
    for _ in 0..5 {
        assert_eq!(
            unlock(&state, &session, "000000").await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    // Even the correct PIN is refused while the address is locked.
    assert_eq!(
        unlock(&state, &session, "999000").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// 70.3: changing the PIN proves the current one, so a wrong guess there
/// must count against the same five-in-ten-minutes budget as `unlock`.
/// Otherwise a session could guess an existing PIN without limit through the
/// change route and then unlock with it.
#[tokio::test]
async fn wrong_current_pins_lock_the_change_as_unlock_does() {
    let state = state().await;
    let session = login(&state).await;
    assert_eq!(
        set_pin(&state, &session, "123456").await.status(),
        StatusCode::OK
    );
    for _ in 0..5 {
        let wrong = call(
            &state,
            request(
                Method::POST,
                "/api/trading/pin",
                Some(json!({"pin": "777777", "currentPin": "000000"})),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    let locked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "777777", "currentPin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn the_pin_can_change_and_a_network_may_kill_but_not_set_it() {
    let state = state().await.with_open_nets("198.51.100.0/24");
    let session = login(&state).await;
    set_pin(&state, &session, "123456").await;

    let wrong = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "777777", "currentPin": "000000"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let changed = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "777777", "currentPin": "123456"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    assert_eq!(
        unlock(&state, &session, "123456").await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        unlock(&state, &session, "777777").await.status(),
        StatusCode::OK
    );

    // An open-network client (no cookie) may kill, but not set the PIN.
    let mut open = request(Method::POST, "/api/trading/kill", None, None);
    open.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 3], 40000))));
    assert_eq!(call(&state, open).await.status(), StatusCode::OK);
    let mut open = request(
        Method::POST,
        "/api/trading/pin",
        Some(json!({"pin": "888888", "currentPin": "777777"})),
        None,
    );
    open.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([198, 51, 100, 3], 40000))));
    let refused = call(&state, open).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(body(refused).await["error"]["code"], "session_required");
}

#[tokio::test]
async fn nothing_works_before_a_pin_exists() {
    let state = state().await;
    let session = login(&state).await;
    assert_eq!(
        unlock(&state, &session, "123456").await.status(),
        StatusCode::BAD_REQUEST
    );
    let current = trading_state(&state, &session).await;
    assert_eq!(current["pinSet"], false);
    assert_eq!(current["unlocked"], false);
}

#[tokio::test]
async fn a_token_with_no_owner_does_not_borrow_an_unlock_cookie() {
    let state = state().await;
    let session = login(&state).await;
    assert_eq!(
        set_pin(&state, &session, "123456").await.status(),
        StatusCode::OK
    );
    let unlocked = unlock(&state, &session, "123456").await;
    assert_eq!(unlocked.status(), StatusCode::OK);
    let trading = cookie(&unlocked, "ocd_trading").expect("trading cookie");
    let account = tradable_account(&state, &session).await;

    let mut mint = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": "legacy",
            "scopes": ["read", "trade"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"],
            "dailyQuota": 0,
        })),
        Some(&session),
    );
    mint.headers_mut().append(
        header::COOKIE,
        header::HeaderValue::from_str(&format!("{COOKIE}={trading}")).expect("cookie"),
    );
    let minted = call(&state, mint).await;
    let minted_status = minted.status();
    let created = body(minted).await;
    assert_eq!(minted_status, StatusCode::OK, "{created}");
    let token = created["token"].as_str().expect("token").to_owned();
    sqlx::query("UPDATE api_tokens SET user_id = NULL WHERE label = 'legacy'")
        .execute(&state.pool)
        .await
        .expect("clear owner");

    let mut probe = request(Method::GET, "/api/trading/state", None, None);
    probe.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    probe.headers_mut().insert(
        header::COOKIE,
        format!("{COOKIE}={trading}").parse().expect("cookie"),
    );
    probe
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("account"));
    let response = call(&state, probe).await;
    assert_eq!(response.status(), StatusCode::OK);
    let state_json = body(response).await;
    assert_eq!(
        state_json["unlocked"], false,
        "an ownerless token borrowed another user's unlock"
    );
}

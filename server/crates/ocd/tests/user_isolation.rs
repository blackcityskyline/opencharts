//! Design test 1 in docs/design/ACCOUNTS.md (ROADMAP 69.3): a second user
//! cannot read or write the first one's rows on any route. The first user's
//! rows carry a marker; the second walks every GET route in the 51.12 table
//! and the marker must not appear, and writes that name the first user's
//! rows must refuse without touching them.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, openapi, AppState, ServerEvent};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tower::ServiceExt;

const MARKER: &str = "USER1SECRET7f3a";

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

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .expect("body");
    String::from_utf8_lossy(&bytes).into_owned()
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
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "login as {name}: {}",
        text(response).await
    );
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

async fn seed_owner_rows(pool: &SqlitePool, owner_id: i64) {
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, created_at, user_id) \
         VALUES ('acc1', ?, 'paper', 'demo', 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO sources (id, owner, kind, label, environment, enabled, status, \
         created_at, updated_at, user_id) VALUES ('src1', 'owner', 'oanda', ?, '', 0, 'new', 1, 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, setup, tick_size, \
         lots_total, entry_avg, source, created_at, updated_at, user_id) \
         VALUES ('trade1', 'EURUSD', 'buy', 1, 'open', ?, '0.00001', 0.1, 110000, 'manual', 1, 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO alert_events (drawing_id, symbol, kind, price, ts, message, user_id) \
         VALUES ('d1', 'EURUSD', 'cross', 1.1, 1, ?, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at, user_id) \
         VALUES ('tok1', ?, 'ocd_x', 'h1', '[\"read\"]', 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO saved_queries (name, description, query, created_at, updated_at, user_id) \
         VALUES ('q1', ?, '{}', 1, 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO named_metrics (name, description, metric, unit, aggregates, created_at, updated_at, user_id) \
         VALUES ('m1', ?, 'range', 'price', '[]', 1, 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO tags (id, name, color, user_id) VALUES ('tag1', ?, NULL, ?)")
        .bind(MARKER)
        .bind(owner_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO audit (ts, actor, action, detail_json, result, user_id) \
         VALUES (1, 'owner', 'journal.delete', ?, 'ok', ?)",
    )
    .bind(format!("{{\"note\":\"{MARKER}\"}}"))
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO proxies (id, owner, name, kind, host, port, username, password_ref, \
         created_at, user_id) VALUES ('pxy1', 'owner', ?, 'http', '127.0.0.1', 8080, '', NULL, 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO cost_profiles (id, owner, name, notes, created_at, user_id) \
         VALUES ('cst1', 'owner', ?, '', 1, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO order_drafts (id, token_id, account_id, symbol, side, kind, lots, created_at, \
         expires_at, state, note, user_id) VALUES ('dft1', 'tok1', 'acc1', 'EURUSD', 'buy', \
         'market', 0.1, 1, 9999999999, 'open', ?, ?)",
    )
    .bind(MARKER)
    .bind(owner_id)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn second_user_sees_none_of_the_first_users_rows_on_any_route() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner_token = login(&state, "owner", "secret").await;
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let second_id = ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");

    seed_owner_rows(&pool, owner_id).await;
    // A kv row of the owner's, written through the API like the terminal does.
    let put = call(
        &state,
        request(
            Method::PUT,
            "/api/kv/oc_drawings_EURUSD",
            Some(json!({ "value": MARKER })),
            Some(&owner_token),
        ),
    )
    .await;
    assert_eq!(
        put.status(),
        StatusCode::OK,
        "owner kv put: {}",
        text(put).await
    );

    let second_token = login(&state, "second", "pw2").await;

    // The walk: every GET route in the 51.12 table, as the second user.
    let mut checked = 0;
    for route in openapi::protected_routes() {
        if route.method != Method::GET {
            continue;
        }
        let mut path = route.path.to_owned();
        while let Some(open) = path.find('{') {
            let close = path.find('}').expect("balanced braces");
            path.replace_range(open..=close, "nope");
        }
        let uri = format!("/api{path}?symbol=EURUSD&tf=1m&from=0&to=9999999999&limit=5");
        let response = call(
            &state,
            request(Method::GET, &uri, None, Some(&second_token)),
        )
        .await;
        let status = response.status();
        let body = text(response).await;
        assert_ne!(
            status,
            StatusCode::UNAUTHORIZED,
            "second user's session refused by {}",
            route.path
        );
        assert!(
            !body.contains(MARKER),
            "second user read the first user's marker via {}: {body}",
            route.path
        );
        checked += 1;
    }
    assert!(checked >= 20, "the walk covered only {checked} GET routes");

    // Writes naming the first user's rows refuse, and change nothing.
    let write = call(
        &state,
        request(
            Method::PUT,
            "/api/kv/oc_drawings_EURUSD",
            Some(json!({ "value": "USER2VALUE" })),
            Some(&second_token),
        ),
    )
    .await;
    assert_eq!(write.status(), StatusCode::OK);
    let owner_view = call(
        &state,
        request(
            Method::GET,
            "/api/kv/oc_drawings_EURUSD",
            None,
            Some(&owner_token),
        ),
    )
    .await;
    assert_eq!(owner_view.status(), StatusCode::OK);
    let owner_body = text(owner_view).await;
    assert!(
        owner_body.contains(MARKER) && !owner_body.contains("USER2VALUE"),
        "second user's kv write landed on the first user's row: {owner_body}"
    );

    for (method, uri, body) in [
        (Method::GET, "/api/journal/trades/trade1", None),
        (
            Method::PATCH,
            "/api/journal/trades/trade1",
            Some(json!({ "starred": true })),
        ),
        (Method::GET, "/api/accounts/acc1", None),
        (Method::DELETE, "/api/accounts/acc1", None),
        (Method::DELETE, "/api/sources/src1", None),
        (
            Method::PATCH,
            "/api/proxies/pxy1",
            Some(json!({ "name": "renamed by the second user" })),
        ),
        (Method::DELETE, "/api/proxies/pxy1", None),
        (Method::DELETE, "/api/api-tokens/tok1", None),
    ] {
        let response = call(
            &state,
            request(method.clone(), uri, body, Some(&second_token)),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{method} {uri} reached the first user's row"
        );
    }

    // A confirm names the first user's draft: the PIN gate answers first
    // (403, his session never unlocked), and either way nothing executes.
    let confirm = call(
        &state,
        request(
            Method::POST,
            "/api/trading/drafts/dft1/confirm",
            None,
            Some(&second_token),
        ),
    )
    .await;
    assert!(
        matches!(
            confirm.status(),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ),
        "confirm status {}",
        confirm.status()
    );
    let (draft_state,): (String,) =
        sqlx::query_as("SELECT state FROM order_drafts WHERE id = 'dft1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(draft_state, "open");

    // The second user's own rows exist under his id, and only his.
    let (owned,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM kv WHERE key = 'oc_drawings_EURUSD' AND user_id = ?")
            .bind(second_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(owned, 1);
}

/// 69.11 (1): a snapshot carries every user's rows and the attachments index,
/// so only the owner may ask for one. Refused by name, not with a bare 403.
#[tokio::test]
async fn the_backup_routes_belong_to_the_owner() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner_token = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second_token = login(&state, "second", "pw2").await;

    for (method, path) in [
        (Method::POST, "/api/admin/backup"),
        (Method::GET, "/api/admin/backup/status"),
    ] {
        let refused = call(
            &state,
            request(method.clone(), path, None, Some(&second_token)),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{path}");
        let body = text(refused).await;
        assert!(body.contains("owner_only"), "{path} said {body}");

        // The owner is not refused by the gate; the snapshot itself may still
        // fail for want of a database file, which is a different answer.
        let allowed = call(
            &state,
            request(method.clone(), path, None, Some(&owner_token)),
        )
        .await;
        assert_ne!(
            allowed.status(),
            StatusCode::FORBIDDEN,
            "{path} for the owner"
        );
        // Locked out is not "allowed": a 401 would pass the check above.
        assert_ne!(
            allowed.status(),
            StatusCode::UNAUTHORIZED,
            "{path} for the owner"
        );
        assert!(
            !text(allowed).await.contains("owner_only"),
            "{path} for the owner"
        );
    }
}

/// 69.11 (2): the storage aggregate was the box's total; it is one user's.
#[tokio::test]
async fn journal_storage_counts_only_your_own_attachments() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    login(&state, "owner", "secret").await;
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    seed_owner_rows(&pool, owner_id).await;
    sqlx::query(
        "INSERT INTO attachments (id, trade_id, kind, path, mime, bytes, user_id) \
         VALUES ('att1', 'trade1', 'upload', 'attachments/2026/01/att1.png', 'image/png', 4096, ?)",
    )
    .bind(owner_id)
    .execute(&pool)
    .await
    .unwrap();

    let second_token = login(&state, "second", "pw2").await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/journal/storage",
            None,
            Some(&second_token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&text(response).await).expect("json");
    assert_eq!(
        body["count"], 0,
        "the second user counted the owner's file: {body}"
    );
    assert_eq!(body["bytes"], 0, "{body}");

    let owner_token = login(&state, "owner", "secret").await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/journal/storage",
            None,
            Some(&owner_token),
        ),
    )
    .await;
    let body: Value = serde_json::from_str(&text(response).await).expect("json");
    assert_eq!(body["count"], 1, "{body}");
    assert_eq!(body["bytes"], 4096, "{body}");
}

/// 69.11 (3): the PIN is the user's, not a box-wide singleton. A second user
/// has none, so the owner's PIN cannot unlock money for him.
#[tokio::test]
async fn a_pin_belongs_to_the_user_who_set_it() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner_token = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second_token = login(&state, "second", "pw2").await;

    let set = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&owner_token),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK, "{}", text(set).await);

    let own = call(
        &state,
        request(Method::GET, "/api/trading/state", None, Some(&owner_token)),
    )
    .await;
    let own: Value = serde_json::from_str(&text(own).await).expect("json");
    assert_eq!(own["pinSet"], true, "{own}");

    let other = call(
        &state,
        request(Method::GET, "/api/trading/state", None, Some(&second_token)),
    )
    .await;
    let other: Value = serde_json::from_str(&text(other).await).expect("json");
    assert_eq!(
        other["pinSet"], false,
        "the second user inherited a PIN: {other}"
    );

    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&second_token),
        ),
    )
    .await;
    assert_eq!(
        unlocked.status(),
        StatusCode::BAD_REQUEST,
        "the owner's PIN unlocked the second user: {}",
        text(unlocked).await
    );
    let body = text(unlocked).await;
    assert!(body.contains("no PIN is set yet"), "{body}");

    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&owner_token),
        ),
    )
    .await;
    assert_eq!(
        unlocked.status(),
        StatusCode::OK,
        "{}",
        text(unlocked).await
    );
}

/// 69.11 (3): a database written before the PIN moved still has the hash in
/// `trading_state` row 1. The startup step copies it to the owner once and
/// only then clears the old column; running it again changes nothing.
#[tokio::test]
async fn the_legacy_pin_moves_to_the_owner_once() {
    let pool = db::open_memory().await.unwrap();
    let owner_id = ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("owner");
    sqlx::query("DELETE FROM trading_pins")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE trading_state SET pin_hash = 'legacy-hash', user_id = ? WHERE id = 1")
        .bind(owner_id)
        .execute(&pool)
        .await
        .unwrap();

    ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("second start");

    let (moved,): (String,) = sqlx::query_as("SELECT pin_hash FROM trading_pins WHERE user_id = ?")
        .bind(owner_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(moved, "legacy-hash");
    let (left,): (String,) = sqlx::query_as("SELECT COALESCE(pin_hash, '') FROM trading_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, "", "the singleton kept the hash");

    // Idempotent: a third start finds nothing to copy and does not resurrect
    // the old column or duplicate the row.
    ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("third start");
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM trading_pins")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let (left,): (String,) = sqlx::query_as("SELECT COALESCE(pin_hash, '') FROM trading_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, "");
}

/// 70.24 (3) reviewer: the raised box-wide switch must survive an upgrade
/// that runs migrations before any user row exists, carried once by
/// `ensure_owner`, and clearing the legacy column must not resurrect it.
#[tokio::test]
async fn the_legacy_kill_switch_carries_to_the_owner_once() {
    let pool = db::open_memory().await.unwrap();
    // A pre-account database: migration 0051 created the table while `users`
    // was empty, and the old singleton still holds the raised switch.
    sqlx::query("UPDATE trading_state SET kill_switch = 1 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let owner_id = ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("owner");
    let legacy: i64 = sqlx::query_scalar("SELECT kill_switch FROM trading_state WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(legacy, 0, "the legacy singleton kept the raised switch");
    let carried: Option<i64> =
        sqlx::query_scalar("SELECT kill_switch FROM trading_kill_switches WHERE user_id = ?")
            .bind(owner_id)
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(
        carried,
        Some(1),
        "the raised switch was not carried to the owner"
    );

    // Clearing the carried switch sticks: a later start finds no legacy flag.
    sqlx::query("UPDATE trading_kill_switches SET kill_switch = 0 WHERE user_id = ?")
        .bind(owner_id)
        .execute(&pool)
        .await
        .unwrap();
    ocd::users::ensure_owner(&pool, "owner")
        .await
        .expect("second start");
    let still: i64 =
        sqlx::query_scalar("SELECT kill_switch FROM trading_kill_switches WHERE user_id = ?")
            .bind(owner_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(still, 0, "a cleared switch was resurrected");
}

async fn kill_switch_of(state: &AppState, session: &str) -> bool {
    let response = call(
        state,
        request(Method::GET, "/api/trading/state", None, Some(session)),
    )
    .await;
    let body: Value = serde_json::from_str(&text(response).await).expect("json");
    body["killSwitch"] == json!(true)
}

async fn set_pin_and_unlock(state: &AppState, session: &str, pin: &str) -> String {
    let set = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": pin })),
            Some(session),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK, "set pin: {}", text(set).await);
    let unlocked = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": pin })),
            Some(session),
        ),
    )
    .await;
    let status = unlocked.status();
    let cookie = unlocked
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .and_then(|pair| pair.strip_prefix("ocd_trading="))
        .map(str::to_owned);
    assert_eq!(status, StatusCode::OK, "unlock: {}", text(unlocked).await);
    cookie.expect("unlock cookie")
}

fn with_header(mut request: Request<Body>, name: &str, value: &str) -> Request<Body> {
    let name: axum::http::HeaderName = name.parse().expect("header name");
    let value: axum::http::HeaderValue = value.parse().expect("header value");
    request.headers_mut().insert(name, value);
    request
}

async fn json_body(response: Response) -> Value {
    serde_json::from_str(&text(response).await).expect("json body")
}

async fn create_paper(state: &AppState, session: &str, label: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": label,
                "platform": "paper",
                "mode": "demo",
                "startingBalance": 10_000.0,
                "currency": "USD",
                "accounting": "hedging"
            })),
            Some(session),
        ),
    )
    .await;
    let status = response.status();
    let body = json_body(response).await;
    assert_eq!(status, StatusCode::OK, "create paper: {body}");
    body["id"].as_str().expect("account id").to_owned()
}

async fn create_token(state: &AppState, session: &str, unlock: &str, label: &str) -> String {
    let mut token = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({
            "label": label,
            "scopes": ["trade", "read"],
            "maxLots": 1.0,
            "symbols": ["EURUSD"]
        })),
        Some(session),
    );
    token.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let response = call(state, token).await;
    let status = response.status();
    let body = json_body(response).await;
    assert_eq!(status, StatusCode::OK, "create token: {body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn insert_auto_mode(state: &AppState, token: &str, account: &str) {
    sqlx::query(
        "INSERT INTO agent_modes (token_id, account_id, mode, symbols, created_at, updated_at) \
         VALUES (?, ?, 'auto', '[]', 0, 0)",
    )
    .bind(token)
    .bind(account)
    .execute(&state.pool)
    .await
    .expect("agent mode");
}

/// 70.24 (3): kill switches and unlock tokens belong to one user; only the
/// explicit owner-only action stops every user at once.
#[tokio::test]
async fn kill_switches_and_unlock_tokens_are_per_user() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    let second_id = ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();

    set_pin_and_unlock(&state, &owner, "111111").await;
    set_pin_and_unlock(&state, &second, "222222").await;
    let tokens = |state: AppState, user_id: i64| async move {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM unlock_tokens WHERE user_id = ?")
                .bind(user_id)
                .fetch_one(&state.pool)
                .await
                .unwrap();
        count
    };
    assert_eq!(tokens(state.clone(), owner_id).await, 1);
    assert_eq!(tokens(state.clone(), second_id).await, 1);

    // Owner kill stops only the owner and drops only the owner's token.
    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&owner)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK, "{}", text(killed).await);
    assert!(kill_switch_of(&state, &owner).await);
    assert!(
        !kill_switch_of(&state, &second).await,
        "the owner's kill stopped another user"
    );
    assert_eq!(tokens(state.clone(), owner_id).await, 0);
    assert_eq!(
        tokens(state.clone(), second_id).await,
        1,
        "the owner's kill dropped another user's token"
    );

    // Unlocking the owner clears only the owner's switch.
    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "111111" })),
            Some(&owner),
        ),
    )
    .await;
    assert_eq!(
        unlocked.status(),
        StatusCode::OK,
        "{}",
        text(unlocked).await
    );
    assert!(!kill_switch_of(&state, &owner).await);

    // The second user's kill leaves the owner free, and the owner's unlock
    // does not clear the second user's switch.
    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&second)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK, "{}", text(killed).await);
    assert!(kill_switch_of(&state, &second).await);
    assert!(!kill_switch_of(&state, &owner).await);
    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "111111" })),
            Some(&owner),
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK);
    assert!(
        kill_switch_of(&state, &second).await,
        "another user's unlock cleared this user's switch"
    );
    let unlocked = call(
        &state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "222222" })),
            Some(&second),
        ),
    )
    .await;
    assert_eq!(unlocked.status(), StatusCode::OK);
    assert!(!kill_switch_of(&state, &second).await);

    // The explicit owner-only all-users action stops everyone and revokes
    // everyone's unlock token.
    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill-all", None, Some(&owner)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK, "{}", text(killed).await);
    assert!(kill_switch_of(&state, &owner).await);
    assert!(kill_switch_of(&state, &second).await);
    assert_eq!(tokens(state.clone(), owner_id).await, 0);
    assert_eq!(tokens(state.clone(), second_id).await, 0);

    // A second user cannot use the all-users action.
    let refused = call(
        &state,
        request(Method::POST, "/api/trading/kill-all", None, Some(&second)),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(text(refused).await.contains("owner_only"));
}

/// 70.24 (3 reviewer): the per-user kill switch, account ownership and agent
/// caps are enforced by the real trade guards and token middleware, not only
/// by the state endpoint.
#[tokio::test]
async fn trading_and_agent_guards_enforce_per_user_switches() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret").with_symbol_spec(
        "EURUSD",
        oc_core::journal::SymbolSpec {
            tick_size: 0.0001,
            tick_value: 10.0,
            contract_size: 100_000.0,
            swap: None,
        },
    );
    state.announce(ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: 1_000,
    });
    let owner = login(&state, "owner", "secret").await;
    let second_id = ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let owner_account = create_paper(&state, &owner, "Owner paper").await;
    let second_account = create_paper(&state, &second, "Second paper").await;

    let owner_unlock = set_pin_and_unlock(&state, &owner, "111111").await;
    let second_unlock = set_pin_and_unlock(&state, &second, "222222").await;
    let owner_token = create_token(&state, &owner, &owner_unlock, "owner bot").await;
    let second_token = create_token(&state, &second, &second_unlock, "second bot").await;
    let owner_token_id: String =
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'owner bot' AND user_id = ?")
            .bind(owner_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let second_token_id: String =
        sqlx::query_scalar("SELECT id FROM api_tokens WHERE label = 'second bot' AND user_id = ?")
            .bind(second_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    insert_auto_mode(&state, &owner_token_id, &owner_account).await;
    insert_auto_mode(&state, &second_token_id, &second_account).await;

    // The owner's kill switch stops the owner's session and token, not the
    // second user's.
    let killed = call(
        &state,
        request(Method::POST, "/api/trading/kill", None, Some(&owner)),
    )
    .await;
    assert_eq!(killed.status(), StatusCode::OK, "{}", text(killed).await);

    let owner_orders = with_header(
        request(
            Method::GET,
            &format!("/api/trading/accounts/{owner_account}/orders"),
            None,
            Some(&owner),
        ),
        "x-ocd-account",
        &owner_account,
    );
    let refused = call(&state, owner_orders).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(text(refused).await.contains("kill_switch"));

    let second_orders = with_header(
        request(
            Method::GET,
            &format!("/api/trading/accounts/{second_account}/orders"),
            None,
            Some(&second),
        ),
        "x-ocd-account",
        &second_account,
    );
    let allowed = call(&state, second_orders).await;
    assert_eq!(allowed.status(), StatusCode::OK, "{}", text(allowed).await);

    // The second user cannot reach the owner's account through authorize or
    // through an agent token, even with the owner's account header.
    let cross = with_header(
        request(
            Method::GET,
            &format!("/api/trading/accounts/{owner_account}/orders"),
            None,
            Some(&second),
        ),
        "x-ocd-account",
        &owner_account,
    );
    assert_eq!(call(&state, cross).await.status(), StatusCode::NOT_FOUND);
    let cross_token = with_header(
        with_header(
            request(
                Method::GET,
                &format!("/api/trading/accounts/{owner_account}/orders"),
                None,
                None,
            ),
            "x-ocd-account",
            &owner_account,
        ),
        "authorization",
        &format!("Bearer {second_token}"),
    );
    assert_eq!(
        call(&state, cross_token).await.status(),
        StatusCode::NOT_FOUND
    );

    // The token middleware runs the kill switch per token owner.
    let owner_via_token = with_header(
        with_header(
            request(
                Method::GET,
                &format!("/api/trading/accounts/{owner_account}/orders"),
                None,
                None,
            ),
            "x-ocd-account",
            &owner_account,
        ),
        "authorization",
        &format!("Bearer {owner_token}"),
    );
    let refused = call(&state, owner_via_token).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(text(refused).await.contains("kill_switch"));
    let second_via_token = with_header(
        with_header(
            request(
                Method::GET,
                &format!("/api/trading/accounts/{second_account}/orders"),
                None,
                None,
            ),
            "x-ocd-account",
            &second_account,
        ),
        "authorization",
        &format!("Bearer {second_token}"),
    );
    let allowed = call(&state, second_via_token).await;
    assert_eq!(allowed.status(), StatusCode::OK, "{}", text(allowed).await);

    // guard_caps: the second user's auto agent still places on his account
    // while the owner's switch is on; the owner's agent is refused.
    let mut second_order = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "second-agent-order",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.1,
            "stop": 1.09
        })),
        None,
    );
    second_order = with_header(second_order, "x-ocd-account", &second_account);
    second_order = with_header(
        second_order,
        "authorization",
        &format!("Bearer {second_token}"),
    );
    let placed = call(&state, second_order).await;
    assert_eq!(placed.status(), StatusCode::OK, "{}", text(placed).await);
    let mut owner_order = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "owner-agent-order",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.1,
            "stop": 1.09
        })),
        None,
    );
    owner_order = with_header(owner_order, "x-ocd-account", &owner_account);
    owner_order = with_header(
        owner_order,
        "authorization",
        &format!("Bearer {owner_token}"),
    );
    let refused = call(&state, owner_order).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert!(text(refused).await.contains("kill_switch"));
}

/// 70.8 reviewer: sweep, holdout and rerun once submitted with `user_id=None`,
/// which no HTTP caller could ever list, fetch or cancel. They belong to the
/// acting user like a direct `/api/backtest/jobs` submission.
#[tokio::test]
async fn sweep_holdout_and_rerun_jobs_belong_to_the_caller() {
    let lab = std::env::temp_dir().join(format!("ocd-sweep-owner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&lab);
    std::env::set_var("OCD_LAB_DIR", &lab);
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;

    let source = "strategy({ id: 's', name: 's' });";
    let step = json!({
        "time": 1_700_000_040, "open": 1.1, "high": 1.1, "low": 1.1,
        "close": 1.1, "volume": 1.0
    });
    let config = json!({ "symbol": "EURUSD", "stepSeconds": 60, "steps": [step] });

    let sweep = call(
        &state,
        request(
            Method::POST,
            "/api/backtest/sweeps",
            Some(json!({ "source": source, "config": config, "variants": [{ "period": 10 }] })),
            Some(&owner),
        ),
    )
    .await;
    let status = sweep.status();
    let body = json_body(sweep).await;
    assert_eq!(status, StatusCode::OK, "sweep: {body}");
    let sweep_job = body["jobs"][0].as_str().expect("job id").to_owned();

    let holdout = call(
        &state,
        request(
            Method::POST,
            "/api/backtest/holdout",
            Some(json!({ "source": source, "config": {}, "steps": [step] })),
            Some(&owner),
        ),
    )
    .await;
    let status = holdout.status();
    let body = json_body(holdout).await;
    assert_eq!(status, StatusCode::OK, "holdout: {body}");
    let holdout_job = body["id"].as_str().expect("job id").to_owned();

    let job_request = ocd::backtest::JobRequest {
        source: source.to_owned(),
        config: config.clone(),
    };
    let report = json!({ "ok": true, "fills": [], "orders": [], "trades": [], "account": {} });
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let run_id = state
        .lab()
        .record(Some(owner_id), &job_request, &report)
        .expect("record");
    let rerun = call(
        &state,
        request(
            Method::POST,
            &format!("/api/backtest/runs/{run_id}/rerun"),
            None,
            Some(&owner),
        ),
    )
    .await;
    let status = rerun.status();
    let body = json_body(rerun).await;
    assert_eq!(status, StatusCode::OK, "rerun: {body}");
    let rerun_job = body["id"].as_str().expect("job id").to_owned();

    for job in [&sweep_job, &holdout_job, &rerun_job] {
        let own = call(
            &state,
            request(
                Method::GET,
                &format!("/api/backtest/jobs/{job}"),
                None,
                Some(&owner),
            ),
        )
        .await;
        assert_eq!(own.status(), StatusCode::OK, "owner job {job}");
        let other = call(
            &state,
            request(
                Method::GET,
                &format!("/api/backtest/jobs/{job}"),
                None,
                Some(&second),
            ),
        )
        .await;
        assert_eq!(
            other.status(),
            StatusCode::NOT_FOUND,
            "second user job {job}"
        );
    }
    std::env::remove_var("OCD_LAB_DIR");
    let _ = std::fs::remove_dir_all(&lab);
}

#[tokio::test]
async fn a_manual_trade_freezes_only_its_owners_chart_state() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner_token = login(&state, "owner", "secret").await;
    ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let put = call(
        &state,
        request(
            Method::PUT,
            "/api/kv/oc_drawings_EURUSD",
            Some(json!({ "value": format!("[{{\"id\":\"{MARKER}\"}}]") })),
            Some(&owner_token),
        ),
    )
    .await;
    assert_eq!(put.status(), StatusCode::OK, "{}", text(put).await);
    let second_token = login(&state, "second", "pw2").await;
    let created = call(
        &state,
        request(
            Method::POST,
            "/api/journal/trades",
            Some(json!({
                "symbol": "EURUSD",
                "tickSize": 0.0001,
                "tickValue": 10.0,
                "contractSize": 100000.0,
                "fills": [{
                    "ts": 1000, "kind": "entry", "side": "buy",
                    "price": 1.1, "lots": 1.0, "commission": 0.0
                }],
            })),
            Some(&second_token),
        ),
    )
    .await;
    let status = created.status();
    let body = text(created).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created: Value = serde_json::from_str(&body).expect("json");
    let id = created["trade"]["id"]
        .as_str()
        .or_else(|| created["id"].as_str())
        .expect("trade id");
    let detail = call(
        &state,
        request(
            Method::GET,
            &format!("/api/journal/trades/{id}"),
            None,
            Some(&second_token),
        ),
    )
    .await;
    let detail = text(detail).await;
    assert!(
        !detail.contains(MARKER),
        "the second user's frozen chart state leaked the owner's drawings: {detail}"
    );
}

async fn create_journal_token(
    state: &AppState,
    session: &str,
    unlock: &str,
    label: &str,
) -> String {
    let mut token = request(
        Method::POST,
        "/api/api-tokens",
        Some(json!({ "label": label, "scopes": ["read", "journal"] })),
        Some(session),
    );
    token.headers_mut().append(
        header::COOKIE,
        format!("ocd_trading={unlock}").parse().expect("cookie"),
    );
    let response = call(state, token).await;
    let status = response.status();
    let body = json_body(response).await;
    assert_eq!(status, StatusCode::OK, "create token: {body}");
    body["token"].as_str().expect("token").to_owned()
}

async fn mcp_call(state: &AppState, bearer: &str, method: &str, params: Value) -> Value {
    let response = call(
        state,
        with_header(
            request(
                Method::POST,
                "/mcp",
                Some(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })),
                None,
            ),
            "authorization",
            &format!("Bearer {bearer}"),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_body(response).await
}

#[tokio::test]
async fn mcp_resources_and_alerts_keep_to_the_tokens_owner() {
    let pool = db::open_memory().await.unwrap();
    let state = AppState::new(pool.clone(), "secret");
    let owner = login(&state, "owner", "secret").await;
    let second_id = ocd::users::create_user(&pool, "second", "pw2")
        .await
        .expect("second user");
    let second = login(&state, "second", "pw2").await;
    let (owner_id,): (i64,) = sqlx::query_as("SELECT id FROM users WHERE name = 'owner'")
        .fetch_one(&pool)
        .await
        .unwrap();
    for (id, symbol, user) in [
        ("owner-trade", "EURUSD", owner_id),
        ("second-trade", "GBPUSD", second_id),
    ] {
        sqlx::query(
            "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
             entry_avg, source, created_at, updated_at, user_id) \
             VALUES (?, ?, 'buy', 1, 'open', '0.0001', 1.0, 11000, 'manual', 1, 1, ?)",
        )
        .bind(id)
        .bind(symbol)
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Armed alerts for both users, stored as drawings with an alert enabled.
    for (user, symbol, id) in [
        (owner_id, "EURUSD", "owner-alert"),
        (second_id, "GBPUSD", "second-alert"),
    ] {
        let value = json!([{ "id": id, "type": "horizontal", "price": 1.1, "alertEnabled": true }]);
        sqlx::query(
            "INSERT INTO kv (user_id, key, value, rev, updated_at, deleted) \
             VALUES (?, ?, ?, 1, 1, 0)",
        )
        .bind(user)
        .bind(format!("oc_drawings_{symbol}"))
        .bind(value.to_string())
        .execute(&pool)
        .await
        .unwrap();
    }

    let owner_unlock = set_pin_and_unlock(&state, &owner, "111111").await;
    let second_unlock = set_pin_and_unlock(&state, &second, "222222").await;
    let second_token = create_journal_token(&state, &second, &second_unlock, "second bot").await;
    let owner_token = create_journal_token(&state, &owner, &owner_unlock, "owner bot").await;

    let listed = mcp_call(&state, &second_token, "resources/list", json!({})).await;
    let uris: Vec<&str> = listed["result"]["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|row| row["uri"].as_str())
        .collect();
    assert!(
        !uris.contains(&"ocd://journal/trade/owner-trade"),
        "the second user listed the owner's trade: {listed}"
    );
    assert!(
        uris.contains(&"ocd://journal/trade/second-trade"),
        "the second user's own trade is listed: {listed}"
    );

    let alerts = mcp_call(
        &state,
        &owner_token,
        "tools/call",
        json!({ "name": "alerts_list", "arguments": {} }),
    )
    .await;
    let text = alerts["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("owner-alert"), "{alerts}");
    assert!(!text.contains("second-alert"), "{alerts}");

    // A legacy token without a stamped user is still the owner's, not global:
    // it must not list the second user's trade or read the second user's alert.
    sqlx::query("UPDATE api_tokens SET user_id = NULL WHERE label = 'owner bot'")
        .execute(&pool)
        .await
        .unwrap();
    let legacy_list = mcp_call(&state, &owner_token, "resources/list", json!({})).await;
    let legacy_uris: Vec<&str> = legacy_list["result"]["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|row| row["uri"].as_str())
        .collect();
    assert!(
        !legacy_uris.contains(&"ocd://journal/trade/second-trade"),
        "a userless token listed another user's trade: {legacy_list}"
    );
    let legacy_alerts = mcp_call(
        &state,
        &owner_token,
        "tools/call",
        json!({ "name": "alerts_list", "arguments": {} }),
    )
    .await;
    let legacy_text = legacy_alerts["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(!legacy_text.contains("second-alert"), "{legacy_alerts}");
}

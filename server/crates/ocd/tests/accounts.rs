//! 39.2 — accounts CRUD, credential hygiene and the connection probe.

use std::{net::SocketAddr, sync::Arc};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use oc_core::broker::{
    Account as BrokerAccount, Balance, BrokerAdapter, BrokerError, BrokerEvent, Capabilities,
    Order, OrderIntent, OrderPatch, PartClose, PlaceAck, Position,
};
use ocd::{accounts::AdapterFactory, db, secrets::SecretStore, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

/// Answers yes for ordinary credentials, no for `hunter2`, and never echoes
/// what it was given.
struct Fake {
    credential: String,
}

impl BrokerAdapter for Fake {
    fn test_connection(&mut self) -> Result<(), String> {
        if self.credential.contains("hunter2") {
            Err("platform rejected the credentials".to_owned())
        } else {
            Ok(())
        }
    }
    fn capabilities(&self) -> Capabilities {
        unimplemented!("not used by the endpoint")
    }
    fn accounts(&self) -> Vec<BrokerAccount> {
        Vec::new()
    }
    fn balance(&self, _: &str) -> Option<Balance> {
        None
    }
    fn positions(&self, _: &str) -> Vec<Position> {
        Vec::new()
    }
    fn orders(&self, _: &str) -> Vec<Order> {
        Vec::new()
    }
    fn place(&mut self, _: &str, _: &OrderIntent, _: &str) -> Result<PlaceAck, BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn modify(&mut self, _: &str, _: &str, _: &OrderPatch) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn cancel(&mut self, _: &str, _: &str) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn close(&mut self, _: &str, _: &PartClose) -> Result<(), BrokerError> {
        unimplemented!("not used by the endpoint")
    }
    fn events(&mut self) -> Vec<BrokerEvent> {
        Vec::new()
    }
    fn on_tick(&mut self, _: &str, _: f64, _: f64) {}
}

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
    ocd::app(state.clone())
        .oneshot(request)
        .await
        .expect("router")
}

async fn body(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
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

async fn state() -> AppState {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([4_u8; 32], pool.clone()));
    let factory: AdapterFactory = Arc::new(|_platform, credential| {
        Ok(Box::new(Fake {
            credential: credential.to_owned(),
        }) as Box<dyn BrokerAdapter>)
    });
    AppState::new(pool, "secret")
        .with_secrets(Some(store))
        .with_adapters(Some(factory))
}

async fn create(state: &AppState, token: &str, payload: Value) -> Value {
    let response = call(
        state,
        request(Method::POST, "/api/accounts", Some(payload), Some(token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await
}

#[tokio::test]
async fn crud_never_returns_the_credential_or_the_secret_id() {
    let state = state().await;
    let token = login(&state).await;

    let account = create(
        &state,
        &token,
        json!({
            "label": "FTMO 100k",
            "platform": "ctrader",
            "mode": "demo",
            "tags": ["prop", "intraday"],
            "credential": "pw-first-credential",
        }),
    )
    .await;
    let id = account["id"].as_str().expect("id").to_owned();
    assert_eq!(account["label"], "FTMO 100k");
    assert_eq!(account["mode"], "demo");
    assert_eq!(account["hasSecret"], true);
    assert_eq!(account["tradingEnabled"], false);
    assert_eq!(account["tags"], json!(["prop", "intraday"]));
    let text = account.to_string();
    assert!(!text.contains("pw-first-credential"), "{text}");
    assert!(!text.contains("secretId"), "{text}");
    assert!(!text.contains("secret_id"), "{text}");

    let list = body(
        call(
            &state,
            request(Method::GET, "/api/accounts", None, Some(&token)),
        )
        .await,
    )
    .await;
    assert_eq!(list.as_array().expect("list").len(), 1);
    assert!(!list.to_string().contains("pw-first-credential"));

    let one = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(one["id"], id.as_str());
    assert!(!one.to_string().contains("pw-first-credential"));

    // A patch returns the new label and still hides the (replaced) credential.
    let patched = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"label": "FTMO 200k", "credential": "pw-second-credential"})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(patched["label"], "FTMO 200k");
    assert!(!patched.to_string().contains("pw-second-credential"));

    // `platform` is immutable: the broker cannot change under the account.
    let refused = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"platform": "paper"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let unchanged = body(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(unchanged["platform"], "ctrader");
    // A label that says `paper` on a real account is still the owner's label.
    let renamed = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"label": "paper"})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(renamed["label"], "paper");
    assert_eq!(renamed["platform"], "ctrader");

    // Exactly one secret row: the replaced one was deleted.
    let (secrets,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(secrets, 1);

    let removed = body(
        call(
            &state,
            request(
                Method::DELETE,
                &format!("/api/accounts/{id}"),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(removed["ok"], true);
    let gone = call(
        &state,
        request(
            Method::GET,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let (secrets,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM secrets")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(secrets, 0);
}

#[tokio::test]
async fn a_live_account_needs_the_explicit_confirmation() {
    let state = state().await;
    let token = login(&state).await;
    let live = json!({
        "label": "Live",
        "platform": "ctrader",
        "mode": "live",
        "credential": "pw",
        "tradingEnabled": true,
    });
    let refused = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(live.clone()),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);

    let mut confirmed = live;
    confirmed["confirmLive"] = json!(true);
    let created = create(&state, &token, confirmed).await;
    assert_eq!(created["tradingEnabled"], true);
    assert_eq!(created["mode"], "live");

    // Turning a demo account into live+enabled needs the same acknowledgement.
    let demo = create(
        &state,
        &token,
        json!({"label": "Demo", "platform": "ctrader", "mode": "demo"}),
    )
    .await;
    let id = demo["id"].as_str().expect("id");
    let refused = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"mode": "live", "tradingEnabled": true})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let ok = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({"mode": "live", "tradingEnabled": true, "confirmLive": true})),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(ok["tradingEnabled"], true);
}

#[tokio::test]
async fn the_connection_probe_reports_failure_without_the_credential() {
    let state = state().await;
    let token = login(&state).await;
    // Not ctrader: that platform has its own handshake now (50.1), and this
    // test is about the generic adapter probe.
    let good = create(
        &state,
        &token,
        json!({
            "label": "Good",
            "platform": "generic",
            "mode": "demo",
            "credential": "pw-good",
        }),
    )
    .await;
    let bad = create(
        &state,
        &token,
        json!({
            "label": "Bad",
            "platform": "generic",
            "mode": "demo",
            "credential": "hunter2",
        }),
    )
    .await;

    let tested = body(
        call(
            &state,
            request(
                Method::POST,
                &format!("/api/accounts/{}/test", good["id"].as_str().unwrap()),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(tested["ok"], true);

    let failed = body(
        call(
            &state,
            request(
                Method::POST,
                &format!("/api/accounts/{}/test", bad["id"].as_str().unwrap()),
                None,
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["error"], "platform rejected the credentials");
    assert!(!failed.to_string().contains("hunter2"), "{failed}");

    // No credential at all: clear refusal, no crash.
    let bare = create(
        &state,
        &token,
        json!({"label": "Bare", "platform": "generic", "mode": "demo"}),
    )
    .await;
    let refused = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{}/test", bare["id"].as_str().unwrap()),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unknown_mode_is_a_400_and_unknown_account_is_a_404() {
    let state = state().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({"label": "X", "platform": "p", "mode": "paper"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    for (method, path) in [
        (Method::GET, "/api/accounts/nope"),
        (Method::PATCH, "/api/accounts/nope"),
        (Method::DELETE, "/api/accounts/nope"),
        (Method::POST, "/api/accounts/nope/test"),
    ] {
        let body = (method == Method::PATCH || method == Method::DELETE).then(|| json!({}));
        let response = call(&state, request(method, path, body, Some(&token))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

/// 66.5 — a live account's route is a rule matter: it needs the PIN, the row
/// remembers it, and the audit line names the profile, never its password.
#[tokio::test]
async fn a_live_accounts_route_change_needs_the_pin_and_is_audited() {
    let state = state().await;
    let token = login(&state).await;
    let pin = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "123456"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(pin.status(), StatusCode::OK);

    let proxy = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/proxies",
                Some(json!({
                    "name": "box",
                    "kind": "socks5h",
                    "host": "127.0.0.1",
                    "port": 1080,
                    "username": "black",
                    "password": "px-secret",
                })),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    let proxy_id = proxy["id"].as_str().expect("proxy id").to_owned();

    // `ctrader` with a credential is not simulated: the route gate applies.
    let account = create(
        &state,
        &token,
        json!({
            "label": "Live",
            "platform": "ctrader",
            "mode": "live",
            "credential": "pair",
        }),
    )
    .await;
    let id = account["id"].as_str().expect("id").to_owned();
    assert_eq!(account["fallbackDirect"], false);
    assert!(account["proxyId"].is_null());

    let no_pin = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"proxyId": proxy_id, "fallbackDirect": false})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(no_pin.status(), StatusCode::FORBIDDEN);
    let refused = body(no_pin).await;
    assert_eq!(refused["error"]["code"], "pin_required", "{refused}");
    let stored: Option<String> = sqlx::query_scalar("SELECT proxy_id FROM accounts WHERE id = ?")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("row");
    assert!(stored.is_none(), "a refused change must not be written");

    let wrong = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"proxyId": proxy_id, "pin": "000000"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    // A label-only patch is not a route change and still needs no PIN.
    let renamed = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"label": "Live renamed"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(renamed.status(), StatusCode::OK);

    let changed = body(
        call(
            &state,
            request(
                Method::PATCH,
                &format!("/api/accounts/{id}"),
                Some(json!({
                    "proxyId": proxy_id,
                    "fallbackDirect": true,
                    "pin": "123456",
                })),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(changed["proxyId"], proxy_id.as_str(), "{changed}");
    assert_eq!(changed["fallbackDirect"], json!(true));
    assert_eq!(changed["proxyUsed"], proxy_id.as_str());
    assert_eq!(changed["proxyName"], "box (socks5h)");

    // The audit line says which profile and that the fallback is on, and it
    // carries neither the password nor the PIN.
    let details: Vec<(String,)> =
        sqlx::query_as("SELECT detail_json FROM audit WHERE action = 'account.update'")
            .fetch_all(&state.pool)
            .await
            .expect("audit rows");
    let text: String = details.into_iter().map(|(detail,)| detail).collect();
    assert!(text.contains(&proxy_id), "{text}");
    assert!(text.contains("\"fallbackDirect\":true"), "{text}");
    assert!(!text.contains("px-secret"), "{text}");
    assert!(!text.contains("123456"), "{text}");

    // The session arm: no cookie at all never reaches the row.
    let anonymous = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"proxyId": "", "pin": "123456"})),
            None,
        ),
    )
    .await;
    assert!(!anonymous.status().is_success());

    // The paper arm: a simulated account may change its route from the
    // unlocked session alone, without a PIN.
    let paper = create(
        &state,
        &token,
        json!({
            "label": "Paper",
            "platform": "paper",
            "mode": "demo",
            "startingBalance": 10000.0,
        }),
    )
    .await;
    let paper_id = paper["id"].as_str().expect("paper id").to_owned();
    let paper_route = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{paper_id}"),
            Some(json!({"proxyId": proxy_id, "fallbackDirect": true})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(paper_route.status(), StatusCode::OK);
}

/// 66.5 — the route gate is about the pair, not the label: replacing a
/// credential under a route is the same change in two steps.
#[tokio::test]
async fn a_credential_swap_under_a_route_needs_the_pin() {
    let state = state().await;
    let token = login(&state).await;
    let pin = call(
        &state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({"pin": "123456"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(pin.status(), StatusCode::OK);
    let proxy = body(
        call(
            &state,
            request(
                Method::POST,
                "/api/proxies",
                Some(json!({
                    "name": "box",
                    "kind": "http",
                    "host": "127.0.0.1",
                    "port": 3128,
                })),
                Some(&token),
            ),
        )
        .await,
    )
    .await;
    let proxy_id = proxy["id"].as_str().expect("proxy id").to_owned();
    let account = create(
        &state,
        &token,
        json!({
            "label": "Live",
            "platform": "ctrader",
            "mode": "live",
            "credential": "pair",
        }),
    )
    .await;
    let id = account["id"].as_str().expect("id").to_owned();
    let route = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"proxyId": proxy_id, "pin": "123456"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(route.status(), StatusCode::OK);

    // A new pair, no PIN, no route field: still a route change.
    let swap = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/accounts/{id}"),
            Some(json!({"credential": "pair-2"})),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(swap.status(), StatusCode::FORBIDDEN);
    let refused = body(swap).await;
    assert_eq!(refused["error"]["code"], "pin_required", "{refused}");
}

/// 70.25: deleting an account removes every row keyed by its id. The tables
/// with an `account_id` column are discovered from the schema, so a new one
/// fails here until it is cleaned or listed as kept on purpose.
#[tokio::test]
async fn deleting_an_account_removes_every_row_keyed_by_it() {
    const CLEANED: &[&str] = &[
        "agent_modes",
        "broker_events",
        "broker_unknown_orders",
        "import_rows",
        "lab_equity",
        "lab_journal",
        "order_drafts",
        "reconciliations",
        "trade_manager",
    ];
    // The journal's trades stay by design; the audit is append-only.
    const KEPT: &[&str] = &["audit", "trades"];

    let state = state().await;
    let token = login(&state).await;
    let account = create(
        &state,
        &token,
        json!({
            "label": "Delete me",
            "platform": "paper",
            "mode": "demo",
            "startingBalance": 10000.0,
        }),
    )
    .await;
    let id = account["id"].as_str().expect("account id").to_owned();
    let other = create(
        &state,
        &token,
        json!({
            "label": "Keep me",
            "platform": "paper",
            "mode": "demo",
            "startingBalance": 10000.0,
        }),
    )
    .await;
    let other_id = other["id"].as_str().expect("other id").to_owned();

    // Every table that carries an account id is classified.
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(&state.pool)
    .await
    .expect("tables");
    let mut keyed = Vec::new();
    for table in tables {
        let columns: Vec<String> =
            sqlx::query_scalar(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .fetch_all(&state.pool)
                .await
                .expect("columns");
        if columns.iter().any(|column| column == "account_id") {
            keyed.push(table);
        }
    }
    let unclassified: Vec<&String> = keyed
        .iter()
        .filter(|table| !CLEANED.contains(&table.as_str()) && !KEPT.contains(&table.as_str()))
        .collect();
    assert!(
        unclassified.is_empty(),
        "tables keyed by account_id have no cleanup and are not kept on purpose: {unclassified:?}"
    );

    // One row per cleaned table for the deleted account, plus another
    // account's row and the journal trade that must survive by design.
    let statements = [
        format!(
            "INSERT INTO agent_modes (token_id, account_id, mode, created_at, updated_at) \
             VALUES ('tok', '{id}', 'none', 0, 0)"
        ),
        format!(
            "INSERT INTO order_drafts (id, token_id, account_id, symbol, side, kind, lots, created_at, expires_at) \
             VALUES ('draft-{id}', 'tok', '{id}', 'EURUSD', 'buy', 'market', 0.1, 0, 9999999999)"
        ),
        format!(
            "INSERT INTO trade_manager (trade_id, account_id, plan, state, updated_at) \
             VALUES ('tm-{id}', '{id}', '{{}}', '{{}}', 0)"
        ),
        format!(
            "INSERT INTO trades (id, account_id, symbol, side, opened_at, status, tick_size, lots_total, entry_avg, source, created_at, updated_at) \
             VALUES ('trade-{id}', '{id}', 'EURUSD', 'buy', 0, 'open', '0.0001', 0.1, 11000, 'broker', 0, 0)"
        ),
        format!(
            "INSERT INTO import_rows (account_id, hash, trade_id, imported_at) \
             VALUES ('{id}', 'h', 'trade-{id}', 0)"
        ),
        format!(
            "INSERT INTO reconciliations (id, account_id, kind, subject, seen_at) \
             VALUES ('rec-{id}', '{id}', 'stuck_order', 'o1', 0)"
        ),
        format!(
            "INSERT INTO broker_events (account_id, kind, created_at) \
             VALUES ('{id}', 'rejected', 0)"
        ),
        format!(
            "INSERT INTO broker_unknown_orders (account_id, client_order_id, state, intent_json, created_at) \
             VALUES ('{id}', 'c1', 'unknown', '{{}}', 0)"
        ),
        format!(
            "INSERT INTO lab_journal (account_id, ts, kind, body) \
             VALUES ('{id}', 0, 'pause', '{{}}')"
        ),
        format!(
            "INSERT INTO lab_equity (account_id, ts, period, kind, balance, equity) \
             VALUES ('{id}', 0, 0, 'fill', 10000, 10000)"
        ),
        format!(
            "INSERT INTO broker_events (account_id, kind, created_at) \
             VALUES ('{other_id}', 'rejected', 0)"
        ),
    ];
    for statement in statements {
        sqlx::query(&statement)
            .execute(&state.pool)
            .await
            .unwrap_or_else(|error| panic!("seed failed: {statement}: {error}"));
    }

    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/accounts/{id}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    for table in CLEANED {
        let left: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} WHERE account_id = ?"
        ))
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("count");
        assert_eq!(left, 0, "{table} kept rows of the deleted account");
    }
    for table in KEPT {
        let left: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} WHERE account_id = ?"
        ))
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .expect("kept count");
        assert!(left > 0, "{table} must keep the deleted account's history");
    }
    let other_events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM broker_events WHERE account_id = ?")
            .bind(&other_id)
            .fetch_one(&state.pool)
            .await
            .expect("other events");
    assert_eq!(other_events, 1, "another account's rows must stay");
}

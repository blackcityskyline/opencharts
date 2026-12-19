//! 57.2 — reconciliation against a paper account's own broker.
//!
//! Claims: the scan compares the venue with the ledger by position id; a
//! position the ledger lost is listed and can be adopted (one trade, no
//! duplicate); a trade the venue does not hold is listed and can be ignored,
//! and stays ignored; a working order that has sat past the limit is listed as
//! stuck and can be cancelled from the list.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use oc_core::journal::SymbolSpec;
use ocd::{db::open_memory, reconcile, AppState, ServerEvent};
use serde_json::{json, Value};
use tower::ServiceExt;

const SPEC: SymbolSpec = SymbolSpec {
    tick_size: 0.0001,
    tick_value: 10.0,
    contract_size: 100_000.0,
    swap: None,
};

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

fn account_header(mut request: Request<Body>, account: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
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

async fn state() -> AppState {
    AppState::new(open_memory().await.expect("db"), "secret")
        .with_trading_idle(60)
        .with_symbol_spec("EURUSD", SPEC)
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
    cookie(&response, "ocd_session").expect("session")
}

async fn paper_account(state: &AppState, session: &str) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "Paper",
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
    let created = body(response).await;
    created["id"].as_str().expect("account id").to_owned()
}

/// A market order on a quoted symbol: the paper broker fills it, the journal
/// opens the trade, so the two sides agree.
async fn filled_order(state: &AppState, session: &str, account: &str, key: &str) {
    state.announce(ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: 1_000,
    });
    let response = call(
        state,
        account_header(
            request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": key,
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.1,
                    "stop": 1.09
                })),
                Some(session),
            ),
            account,
        ),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        body(response).await
    );
}

async fn differences(state: &AppState, session: &str, account: &str) -> Vec<Value> {
    let response = call(
        state,
        account_header(
            request(
                Method::GET,
                "/api/trading/reconciliation",
                None,
                Some(session),
            ),
            account,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await["differences"]
        .as_array()
        .expect("differences")
        .clone()
}

async fn resolve(
    state: &AppState,
    session: &str,
    account: &str,
    id: &str,
    choice: &str,
) -> Response {
    call(
        state,
        account_header(
            request(
                Method::POST,
                &format!("/api/trading/reconciliation/{id}"),
                Some(json!({ "choice": choice })),
                Some(session),
            ),
            account,
        ),
    )
    .await
}

#[tokio::test]
async fn a_journaled_position_is_not_a_difference() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    filled_order(&state, &session, &account, "r1").await;

    assert_eq!(reconcile::scan(&state).await.expect("scan"), 0);
    assert!(differences(&state, &session, &account).await.is_empty());
}

/// The ledger lost a position the venue still holds: it is listed by position
/// id and adopting it makes exactly one trade.
#[tokio::test]
async fn a_position_the_ledger_lost_is_listed_and_adopted_once() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    filled_order(&state, &session, &account, "r1").await;

    sqlx::query("DELETE FROM trade_fills WHERE trade_id IN (SELECT id FROM trades)")
        .execute(&state.pool)
        .await
        .expect("fills");
    sqlx::query("DELETE FROM trades")
        .execute(&state.pool)
        .await
        .expect("trades");

    assert_eq!(reconcile::scan(&state).await.expect("scan"), 1);
    let listed = differences(&state, &session, &account).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["kind"], json!("position_not_in_ledger"));
    assert_eq!(listed[0]["symbol"], json!("EURUSD"));
    assert_eq!(listed[0]["lots"], json!(0.1));
    assert_eq!(listed[0]["side"], json!("buy"));
    let id = listed[0]["id"].as_str().expect("id").to_owned();

    let response = resolve(&state, &session, &account, &id, "adopt").await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        body(response).await
    );

    let trades: Vec<(String, Option<String>, String, f64)> =
        sqlx::query_as("SELECT id, external_ref, symbol, lots_total FROM trades")
            .fetch_all(&state.pool)
            .await
            .expect("trades");
    assert_eq!(trades.len(), 1, "adopting duplicated the trade: {trades:?}");
    assert_eq!(trades[0].2, "EURUSD");
    assert_eq!(trades[0].3, 0.1);
    assert!(
        trades[0].1.is_some(),
        "the adopted trade has no position id"
    );
    // It belongs to the account's owner, not to whoever asked.
    let owner: (Option<i64>,) = sqlx::query_as("SELECT user_id FROM accounts WHERE id = ?")
        .bind(&account)
        .fetch_one(&state.pool)
        .await
        .expect("account");
    let adopted: (Option<i64>,) =
        sqlx::query_as("SELECT user_id FROM trades WHERE external_ref IS NOT NULL")
            .fetch_one(&state.pool)
            .await
            .expect("trade");
    assert_eq!(adopted.0, owner.0, "the trade landed in another ledger");
    // The venue's entry report does not carry our commissions or swap: an
    // adopted fill must not claim the costs are zero.
    let costs: (i64, i64) = sqlx::query_as(
        "SELECT f.costs_unknown, t.costs_unknown FROM trade_fills f \
         JOIN trades t ON t.id = f.trade_id WHERE t.external_ref IS NOT NULL",
    )
    .fetch_one(&state.pool)
    .await
    .expect("costs");
    assert_eq!(costs.0, 1, "the adopted fill claims known costs");
    assert_eq!(costs.1, 1, "the adopted trade claims known costs");

    // The next scan agrees with the ledger and drops the resolved row.
    assert_eq!(reconcile::scan(&state).await.expect("scan"), 0);
    assert!(differences(&state, &session, &account).await.is_empty());
    // A second adoption of the same id is a 404, not a second trade.
    let again = resolve(&state, &session, &account, &id, "adopt").await;
    assert_eq!(again.status(), StatusCode::NOT_FOUND);
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM trades")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(count.0, 1);
}

/// The ledger holds a trade the venue does not: listed, ignorable, and the
/// choice survives the next scan.
#[tokio::test]
async fn a_trade_the_venue_does_not_hold_is_listed_and_stays_ignored() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    sqlx::query(
        "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, status, \
         tick_size, lots_total, entry_avg, gross, commission, swap, net, source, created_at, updated_at) \
         VALUES ('t1', ?, '9999', 'EURUSD', 'buy', ?, 'open', '0.0001', 0.3, 11000, 0, 0, 0, 0, 'broker', ?, ?)",
    )
    .bind(&account)
    .bind(now - 60)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .expect("trade");

    assert_eq!(reconcile::scan(&state).await.expect("scan"), 1);
    let listed = differences(&state, &session, &account).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["kind"], json!("ledger_not_at_broker"));
    // Ticks are a storage detail: the API speaks prices.
    assert_eq!(listed[0]["entry"], json!(1.1));
    assert_eq!(listed[0]["subject"], json!("t1"));
    let id = listed[0]["id"].as_str().expect("id").to_owned();

    let response = resolve(&state, &session, &account, &id, "ignore").await;
    assert_eq!(response.status(), StatusCode::OK);
    // The scan sees the same difference again and must not resurrect the row.
    assert_eq!(reconcile::scan(&state).await.expect("scan"), 0);
    assert!(differences(&state, &session, &account).await.is_empty());
    let chosen: (Option<String>,) =
        sqlx::query_as("SELECT choice FROM reconciliations WHERE id = ?")
            .bind(&id)
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(chosen.0.as_deref(), Some("ignore"));
    // The trade is untouched: ignoring the venue is not closing the trade.
    let status: (String,) = sqlx::query_as("SELECT status FROM trades WHERE id = 't1'")
        .fetch_one(&state.pool)
        .await
        .expect("trade");
    assert_eq!(status.0, "open");
}

/// A working order past the limit is listed as stuck, and cancelling it from
/// the list drops it from the venue.
#[tokio::test]
async fn a_stuck_order_is_listed_and_cancelled_from_the_list() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    // The tick bus carries the paper broker's clock: the order is stamped with
    // that old time, so it is already past the limit.
    state.announce(ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1000,
        ask: 1.1002,
        ts: 1_000,
    });
    let placed = call(
        &state,
        account_header(
            request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": "s1",
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "limit",
                    "lots": 0.1,
                    "price": 1.05
                })),
                Some(&session),
            ),
            &account,
        ),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK, "{}", body(placed).await);

    assert_eq!(reconcile::scan(&state).await.expect("scan"), 1);
    let listed = differences(&state, &session, &account).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["kind"], json!("stuck_order"));
    let id = listed[0]["id"].as_str().expect("id").to_owned();
    let subject = listed[0]["subject"].as_str().expect("subject").to_owned();

    let response = resolve(&state, &session, &account, &id, "cancel").await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        body(response).await
    );
    let store = ocd::broker::BrokerStore::new(state.pool.clone());
    let broker = state
        .paper()
        .broker(&store, &account)
        .await
        .expect("broker");
    let orders = {
        use oc_core::broker::BrokerAdapter;
        broker.lock().await.orders(&account)
    };
    let order = orders
        .iter()
        .find(|order| order.id == subject)
        .expect("the order is still there");
    assert_eq!(
        order.status,
        oc_core::broker::OrderStatus::Cancelled,
        "the stuck order is still working: {orders:?}"
    );
    assert_eq!(reconcile::scan(&state).await.expect("scan"), 0);
}

/// A choice that does not apply to the kind is refused, and another account's
/// difference is not reachable.
#[tokio::test]
async fn a_choice_is_checked_against_the_kind_and_the_account() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    sqlx::query(
        "INSERT INTO reconciliations (id, account_id, kind, subject, symbol, lots, opened_at, \
         detail, seen_at) VALUES ('d1', ?, 'ledger_not_at_broker', 't1', 'EURUSD', 0.1, 1, 'x', ?)",
    )
    .bind(&account)
    .bind(now)
    .execute(&state.pool)
    .await
    .expect("difference");

    let response = resolve(&state, &session, &account, "d1", "adopt").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = resolve(&state, &session, &account, "d1", "sell-everything").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // 72.1 reviewer: refused resolutions leave an audit row too.
    let refused: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'reconciliation.resolve' AND result = 'refused'",
    )
    .fetch_one(&state.pool)
    .await
    .expect("audit");
    assert!(refused >= 2, "refused resolutions were not audited");

    let other = paper_account(&state, &session).await;
    let response = resolve(&state, &session, &other, "d1", "ignore").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// The ledger already holds a *closed* trade for the position the venue still
/// has. Adopting cannot repair that, so it refuses and the difference stays
/// listed instead of being stamped resolved.
#[tokio::test]
async fn adopting_a_position_the_ledger_already_closed_is_refused() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    filled_order(&state, &session, &account, "r1").await;
    sqlx::query("DELETE FROM trade_fills WHERE trade_id IN (SELECT id FROM trades)")
        .execute(&state.pool)
        .await
        .expect("fills");
    sqlx::query("DELETE FROM trades")
        .execute(&state.pool)
        .await
        .expect("trades");
    assert_eq!(reconcile::scan(&state).await.expect("scan"), 1);
    let listed = differences(&state, &session, &account).await;
    let id = listed[0]["id"].as_str().expect("id").to_owned();
    let position = listed[0]["subject"].as_str().expect("subject").to_owned();

    // The journal caught up between the scan and the click, as a closed trade.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs() as i64;
    sqlx::query(
        "INSERT INTO trades (id, account_id, external_ref, symbol, side, opened_at, closed_at, \
         status, tick_size, lots_total, entry_avg, gross, commission, swap, net, source, \
         created_at, updated_at) \
         VALUES ('closed-1', ?, ?, 'EURUSD', 'buy', ?, ?, 'closed', '0.0001', 0.1, 11000, \
         0, 0, 0, 0, 'broker', ?, ?)",
    )
    .bind(&account)
    .bind(&position)
    .bind(now - 60)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&state.pool)
    .await
    .expect("trade");
    // And the entry the journal already wrote for it: the adopt's own fill is
    // deduped on (trade, ts, kind), so it writes nothing.
    sqlx::query(
        "INSERT INTO trade_fills (trade_id, ts, kind, side, price, lots, gross, commission, \
         swap, user_id) VALUES ('closed-1', ?, 'entry', 'buy', 11000, 0.1, 0, 0, 0, NULL)",
    )
    .bind(listed[0]["openedAt"].as_i64().expect("openedAt"))
    .execute(&state.pool)
    .await
    .expect("fill");

    let response = resolve(&state, &session, &account, &id, "adopt").await;
    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "{}",
        body(response).await
    );
    let still = differences(&state, &session, &account).await;
    assert_eq!(still.len(), 1, "the difference was stamped resolved");
    let trades: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM trades")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(trades.0, 1, "a second trade was written");
}

/// 72.2 reviewer: `ignore` cannot close an unknown order. The trader must
/// adopt or close it as not delivered; the refusal leaves the row open.
#[tokio::test]
async fn an_unknown_order_cannot_be_ignored() {
    let state = state().await;
    let session = login(&state).await;
    let account = paper_account(&state, &session).await;
    sqlx::query(
        "INSERT INTO reconciliations (id, account_id, kind, subject, symbol, side, lots, \
         opened_at, detail, seen_at) VALUES ('u1', ?, 'unknown_order', 'unknown-key', \
         'EURUSD', 'buy', 0.1, 1, 'unknown outcome', 1)",
    )
    .bind(&account)
    .execute(&state.pool)
    .await
    .expect("difference");
    let response = resolve(&state, &session, &account, "u1", "ignore").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body(response).await["error"]["code"], json!("bad_choice"));
    let row: (Option<String>,) =
        sqlx::query_as("SELECT choice FROM reconciliations WHERE id = 'u1'")
            .fetch_one(&state.pool)
            .await
            .expect("row");
    assert_eq!(row.0, None, "the unknown order was silently ignored");
    assert_eq!(differences(&state, &session, &account).await.len(), 1);
}

//! 73.15 — the lab spine: links between runs, accounts, trades and sessions,
//! paper journal source, per-user isolation and delete cleanup.

mod support;

use axum::http::{Method, StatusCode};
use oc_core::{
    broker::{BrokerEvent, CloseReason, Side},
    journal::SymbolSpec,
};
use ocd::{db, journal::JournalService, links, users, AppState};
use serde_json::{json, Value};

const SPEC: SymbolSpec = SymbolSpec {
    tick_size: 0.0001,
    tick_value: 10.0,
    contract_size: 100_000.0,
    swap: None,
};

async fn owner(state: &AppState) -> i64 {
    users::ensure_owner(&state.pool, "owner")
        .await
        .expect("owner")
}

async fn login_as(state: &AppState, name: Option<&str>, password: &str) -> String {
    let response = match name {
        Some(name) => support::login_as_response(state, name, password).await,
        None => support::login_response(state).await,
    };
    let status = response.status();
    if status != StatusCode::OK {
        let body = support::text(response).await;
        panic!("login failed: {status} {body}");
    }
    support::session_cookie(&response)
}

#[tokio::test]
async fn a_paper_fill_is_paper_linked_to_its_account_and_excluded_by_default_stats() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let user = owner(&state).await;
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, created_at, user_id) \
         VALUES ('lab1', 'Lab', 'paper', 'demo', 'g', 1, ?)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("account");
    let mut journal = JournalService::new(pool.clone());
    journal.set_spec("EURUSD", SPEC);
    journal
        .ingest_events(
            "lab1",
            &[
                BrokerEvent::Filled {
                    order_id: "o1".to_owned(),
                    position_id: Some("p1".to_owned()),
                    symbol: "EURUSD".to_owned(),
                    side: Side::Buy,
                    price: 1.1000,
                    lots: 0.1,
                    commission: 0.0,
                    swap: 0.0,
                    costs_unknown: false,
                    entry_time_unknown: false,
                    ts: 1_704_067_200,
                },
                BrokerEvent::Closed {
                    position_id: "p1".to_owned(),
                    price: 1.1050,
                    lots: 0.1,
                    reason: CloseReason::Full,
                    gross: Some(50.0),
                    commission: 0.0,
                    swap: 0.0,
                    costs_unknown: false,
                    ts: 1_704_067_900,
                },
            ],
        )
        .await
        .expect("paper journal");
    let (trade_id, source): (String, String) =
        sqlx::query_as("SELECT id, source FROM trades WHERE account_id = 'lab1'")
            .fetch_one(&pool)
            .await
            .expect("paper trade");
    assert_eq!(source, "paper");

    let session = login_as(&state, None, "secret").await;
    let linked = support::call(
        &state,
        support::session_request(Method::GET, "/api/links?from=account:lab1", None, &session),
    )
    .await;
    assert_eq!(linked.status(), StatusCode::OK);
    let linked = support::body(linked).await;
    let rows = linked["links"].as_array().expect("links");
    assert!(
        rows.iter().any(|row| row["fromKind"] == "account"
            && row["fromId"] == "lab1"
            && row["toKind"] == "trade"
            && row["toId"] == trade_id
            && row["createdBy"] == "engine"),
        "{linked}"
    );

    let default_stats = support::call(
        &state,
        support::session_request(Method::GET, "/api/journal/stats", None, &session),
    )
    .await;
    assert_eq!(default_stats.status(), StatusCode::OK);
    let default_body = support::body(default_stats).await;
    assert_eq!(
        default_body["stats"]["count"], 0,
        "paper must not enter the default statistics: {default_body}"
    );
    let paper_stats = support::call(
        &state,
        support::session_request(
            Method::GET,
            "/api/journal/stats?source=paper",
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(paper_stats.status(), StatusCode::OK);
    let paper_body = support::body(paper_stats).await;
    assert_eq!(paper_body["stats"]["count"], 1, "{paper_body}");
}

#[tokio::test]
async fn run_trades_link_to_the_run_and_survive_delete_and_user_isolation() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let user = owner(&state).await;
    let run = json!({
        "config": {
            "spec": { "tickSize": 0.0001, "contractSize": 100000.0 },
            "costs": {}
        },
        "trades": [{
            "side": "long", "lots": 0.1, "entry": 1.10, "exit": 1.12,
            "openedAt": 1_704_067_200, "closedAt": 1_704_067_900, "symbol": "EURUSD"
        }]
    });
    let written = ocd::experiments::import(&pool, "run-1", "", user, &run)
        .await
        .expect("import run trades");
    assert_eq!(written, 1);
    let trade_id: String = sqlx::query_scalar("SELECT id FROM trades WHERE run_id = 'run-1'")
        .fetch_one(&pool)
        .await
        .expect("trade");
    let session = login_as(&state, None, "secret").await;
    let response = support::call(
        &state,
        support::session_request(Method::GET, "/api/links?from=run:run-1", None, &session),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = support::body(response).await;
    assert!(
        body["links"].as_array().expect("links").iter().any(|row| {
            row["fromKind"] == "run"
                && row["fromId"] == "run-1"
                && row["toKind"] == "trade"
                && row["toId"] == trade_id
        }),
        "{body}"
    );
    // Re-reading the same link from the other side also works.
    let reverse = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!("/api/links?to=trade:{trade_id}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(reverse.status(), StatusCode::OK);
    assert_eq!(support::body(reverse).await["links"][0]["fromId"], "run-1");
    // Deleting the trade cascades its links.
    sqlx::query("DELETE FROM trades WHERE id = ?")
        .bind(&trade_id)
        .execute(&pool)
        .await
        .expect("delete trade");
    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM links WHERE to_id = ?")
        .bind(&trade_id)
        .fetch_one(&pool)
        .await
        .expect("links count");
    assert_eq!(remaining, 0);

    // A second user's link is never visible to the first user.
    let other = users::create_user(&pool, "other", "other-password")
        .await
        .expect("other");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, source, created_at, updated_at, user_id) \
         VALUES ('other-trade', 'EURUSD', 'buy', 1, 'open', '0.0001', 1, 1, 'manual', 1, 1, ?)",
    )
    .bind(other)
    .execute(&pool)
    .await
    .expect("other trade");
    let mut conn = pool.acquire().await.expect("conn");
    links::insert_on(
        &mut conn,
        other,
        "session",
        "s-other",
        "trade",
        "other-trade",
        "trade",
        "owner",
    )
    .await
    .expect("other link");
    drop(conn);
    let other_session = login_as(&state, Some("other"), "other-password").await;
    let foreign = support::call(
        &state,
        support::session_request(
            Method::GET,
            "/api/links?to=trade:other-trade",
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(foreign.status(), StatusCode::OK);
    assert_eq!(support::body(foreign).await["links"], json!([]));
    let own = support::call(
        &state,
        support::session_request(
            Method::GET,
            "/api/links?to=trade:other-trade",
            None,
            &other_session,
        ),
    )
    .await;
    assert_eq!(own.status(), StatusCode::OK);
    assert_eq!(
        support::body(own).await["links"].as_array().map(Vec::len),
        Some(1)
    );
}

#[tokio::test]
async fn legacy_run_trades_are_backfilled_idempotently_and_agents_link_only_their_session() {
    let pool = db::open_memory().await.expect("db");
    let user = users::ensure_owner(&pool, "owner").await.expect("owner");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, source, run_id, created_at, updated_at, user_id) \
         VALUES ('old-run-trade', 'EURUSD', 'buy', 1, 'open', '0.0001', 1, 1, 'backtest', 'old-run', 1, 1, ?)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("legacy trade");
    assert_eq!(
        links::backfill_run_trades(&pool, user)
            .await
            .expect("backfill"),
        1
    );
    assert_eq!(
        links::backfill_run_trades(&pool, user)
            .await
            .expect("idempotent"),
        0
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM links WHERE from_kind = 'run' AND from_id = 'old-run' \
         AND to_kind = 'trade' AND to_id = 'old-run-trade'",
    )
    .fetch_one(&pool)
    .await
    .expect("link count");
    assert_eq!(count, 1);

    let mut conn = pool.acquire().await.expect("conn");
    let denied = links::insert_on(
        &mut conn,
        user,
        "run",
        "old-run",
        "trade",
        "old-run-trade",
        "trade",
        "agent:tok-1",
    )
    .await;
    assert!(
        denied.is_err(),
        "an agent may not link an object it does not own"
    );
    let own_session = links::insert_on(
        &mut conn,
        user,
        "session",
        "tok-1",
        "trade",
        "old-run-trade",
        "context",
        "agent:tok-1",
    )
    .await;
    assert!(own_session.is_ok(), "an agent may link its own session");
}

#[tokio::test]
async fn a_bearer_token_reads_only_links_of_its_visible_accounts() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let user = owner(&state).await;
    for id in ["lab1", "lab2"] {
        sqlx::query(
            "INSERT INTO accounts (id, label, platform, mode, group_name, created_at, user_id) \
             VALUES (?, ?, 'paper', 'demo', 'g', 1, ?)",
        )
        .bind(id)
        .bind(id)
        .bind(user)
        .execute(&pool)
        .await
        .expect("account");
    }
    let plaintext = "ocd_link_scope_token_for_test_000000000";
    let hash = ocd::experiments::sha256_hex(plaintext.as_bytes());
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, allowed_accounts, created_at, user_id) \
         VALUES ('tok-link', 'Scoped', 'ocd_link', ?, '[\"read\"]', '[\"lab1\"]', 1, ?)",
    )
    .bind(&hash)
    .bind(user)
    .execute(&pool)
    .await
    .expect("token");
    let mut conn = pool.acquire().await.expect("conn");
    for account in ["lab1", "lab2"] {
        links::insert_on(
            &mut conn, user, "session", "tok-link", "account", account, "context", "owner",
        )
        .await
        .expect("link");
    }
    drop(conn);
    let response = support::call(
        &state,
        support::bearer_request(
            Method::POST,
            "/mcp",
            Some(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "links_get", "arguments": {"from": "session:tok-link"}}
            })),
            plaintext,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let envelope = support::body(response).await;
    let text = envelope["result"]["content"][0]["text"]
        .as_str()
        .expect("mcp text");
    let body: Value = serde_json::from_str(text).expect("links json");
    let rows = body["links"].as_array().expect("links");
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0]["toId"], "lab1");
}

#[tokio::test]
async fn lab_stats_sees_the_paper_fills_of_its_own_account() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let user = owner(&state).await;
    sqlx::query(
        "INSERT INTO accounts (id, label, platform, mode, group_name, created_at, user_id, lab_owner) \
         VALUES ('lab1', 'Lab', 'paper', 'demo', 'g', 1, ?, 'tok-lab')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("lab account");
    let plaintext = "ocd_lab_stats_token_for_test_0000000000";
    let hash = ocd::experiments::sha256_hex(plaintext.as_bytes());
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at, user_id, max_lab_accounts) \
         VALUES ('tok-lab', 'Lab', 'ocd_lab', ?, '[\"read\",\"journal\"]', 1, ?, 6)",
    )
    .bind(&hash)
    .bind(user)
    .execute(&pool)
    .await
    .expect("token");
    sqlx::query(
        "INSERT INTO trades (id, account_id, symbol, side, opened_at, closed_at, status, \
         tick_size, lots_total, entry_avg, gross, net, source, created_at, updated_at, user_id) \
         VALUES ('paper-trade', 'lab1', 'EURUSD', 'buy', 1, 10, 'closed', '0.0001', 0.1, 11000, 5, 5, 'paper', 1, 1, ?)",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("paper trade");
    let response = support::call(
        &state,
        support::bearer_request(
            Method::POST,
            "/mcp",
            Some(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {"name": "lab_stats", "arguments": {"id": "lab1"}}
            })),
            plaintext,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let envelope = support::body(response).await;
    assert!(envelope.get("error").is_none(), "{envelope}");
    let text = envelope["result"]["content"][0]["text"]
        .as_str()
        .expect("stats text");
    let stats: Value = serde_json::from_str(text).expect("stats json");
    assert_eq!(stats["stats"]["count"], 1, "{stats}");
}

#[tokio::test]
async fn an_agent_cannot_link_its_own_session_to_another_users_trade() {
    let pool = db::open_memory().await.expect("db");
    let user = users::ensure_owner(&pool, "owner").await.expect("owner");
    let other = users::create_user(&pool, "other2", "pw-other-2")
        .await
        .expect("other");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, source, created_at, updated_at, user_id) \
         VALUES ('foreign-trade', 'EURUSD', 'buy', 1, 'open', '0.0001', 1, 1, 'manual', 1, 1, ?)",
    )
    .bind(other)
    .execute(&pool)
    .await
    .expect("other trade");
    let mut conn = pool.acquire().await.expect("conn");
    let result = links::insert_on(
        &mut conn,
        user,
        "session",
        "tok-1",
        "trade",
        "foreign-trade",
        "context",
        "agent:tok-1",
    )
    .await;
    assert!(result.is_err(), "agent linked to another user's trade");
}

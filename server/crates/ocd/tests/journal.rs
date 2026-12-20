//! 42.3 — the journal API: filters, paging, scopes and the delete rule.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{app, db, AppState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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

async fn json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json")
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

/// A two-fill manual trade. Prices are display prices, as the client sends.
#[allow(clippy::too_many_arguments)]
fn manual(
    account: &str,
    symbol: &str,
    side: &str,
    opened: i64,
    closed: Option<i64>,
    entry: f64,
    exit: Option<f64>,
    setup: Option<&str>,
    tags: &[&str],
) -> Value {
    let mut fills = vec![json!({
        "ts": opened, "kind": "entry", "side": side,
        "price": entry, "lots": 1.0, "commission": 0.0,
    })];
    if let (Some(closed), Some(exit)) = (closed, exit) {
        let close_side = if side == "buy" { "sell" } else { "buy" };
        fills.push(json!({
            "ts": closed, "kind": "exit", "side": close_side,
            "price": exit, "lots": 1.0, "commission": 0.0,
        }));
    }
    json!({
        "accountId": account,
        "symbol": symbol,
        "tickSize": 0.0001,
        "tickValue": 10.0,
        "contractSize": 100_000.0,
        "fills": fills,
        "setup": setup,
        "tags": tags,
    })
}

async fn create(state: &AppState, session: &str, body: Value) -> Value {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/journal/trades",
            Some(body),
            Some(session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json(response).await["trade"].clone()
}

async fn list(state: &AppState, session: &str, query: &str) -> Value {
    call(
        state,
        request(
            Method::GET,
            &format!("/api/journal/trades?{query}"),
            None,
            Some(session),
        ),
    )
    .await
    .pipe()
    .await
}

/// Small extension so `list` reads like a request, not a chain.
trait Pipe {
    async fn pipe(self) -> Value;
}

impl Pipe for Response {
    async fn pipe(self) -> Value {
        assert_eq!(self.status(), StatusCode::OK);
        json(self).await
    }
}

async fn seeded() -> (AppState, String) {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let session = login(&state).await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    for (id, group) in [("acc-a", "prop"), ("acc-b", "prop"), ("acc-c", "demo")] {
        sqlx::query(
            "INSERT INTO accounts (id, label, platform, mode, group_name, created_at, user_id) \
             VALUES (?, ?, 'paper', 'demo', ?, 1, ?)",
        )
        .bind(id)
        .bind(id)
        .bind(group)
        .bind(owner_id)
        .execute(&state.pool)
        .await
        .expect("account");
    }

    create(
        &state,
        &session,
        manual(
            "acc-a",
            "EURUSD",
            "buy",
            1_000,
            Some(1_100),
            1.1,
            Some(1.105),
            Some("breakout"),
            &["A"],
        ),
    )
    .await;
    create(
        &state,
        &session,
        manual(
            "acc-b",
            "EURUSD",
            "sell",
            2_000,
            Some(2_100),
            1.2,
            Some(1.205),
            None,
            &[],
        ),
    )
    .await;
    create(
        &state,
        &session,
        manual(
            "acc-c",
            "GBPUSD",
            "buy",
            3_000,
            Some(3_100),
            1.3,
            Some(1.3),
            None,
            &[],
        ),
    )
    .await;
    let star = create(
        &state,
        &session,
        manual(
            "acc-a",
            "XAUUSD",
            "buy",
            4_000,
            Some(4_100),
            2_000.0,
            Some(2_001.0),
            None,
            &["B"],
        ),
    )
    .await;
    create(
        &state,
        &session,
        manual("acc-b", "EURUSD", "buy", 5_000, None, 1.1, None, None, &[]),
    )
    .await;
    let response = call(
        &state,
        request(
            Method::PATCH,
            &format!("/api/journal/trades/{}", star["id"].as_str().unwrap()),
            Some(json!({"starred": true, "rating": 4})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    (state, session)
}

#[tokio::test]
async fn each_filter_narrows_the_list() {
    let (state, session) = seeded().await;
    for (query, total) in [
        ("", 5),
        ("symbol=EURUSD", 3),
        ("side=sell", 1),
        ("result=win", 2),
        ("result=loss", 1),
        ("result=be", 1),
        ("source=manual", 5),
        ("setup=breakout", 1),
        ("tag=A", 1),
        ("accounts=acc-a", 2),
        ("accounts=acc-a,acc-c", 3),
        ("group=prop", 4),
        ("from=2000&to=3000", 2),
        ("starred=true", 1),
        ("starred=false", 4),
    ] {
        let body = list(&state, &session, query).await;
        assert_eq!(body["total"], total, "query `{query}`: {body}");
        assert_eq!(body["trades"].as_array().unwrap().len(), total as usize);
    }
}

#[tokio::test]
async fn paging_is_stable_across_calls() {
    let (state, session) = seeded().await;
    let first = list(&state, &session, "limit=2&offset=0").await;
    let second = list(&state, &session, "limit=2&offset=2").await;
    let ids = |body: &Value| -> Vec<String> {
        body["trades"]
            .as_array()
            .unwrap()
            .iter()
            .map(|trade| trade["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let page_one = ids(&first);
    let page_two = ids(&second);
    assert_eq!(first["total"], 5);
    assert_eq!(page_one.len(), 2);
    assert_eq!(page_two.len(), 2);
    for id in &page_one {
        assert!(!page_two.contains(id), "the pages overlap");
    }
    // Asked twice, the same page is the same list.
    assert_eq!(
        ids(&list(&state, &session, "limit=2&offset=0").await),
        page_one
    );
    // Newest first: the open EURUSD trade is the newest.
    let newest = first["trades"][0]["symbol"].as_str().unwrap();
    assert_eq!(newest, "EURUSD");
    assert_eq!(first["trades"][0]["status"], "open");
}

#[tokio::test]
async fn detail_carries_fills_notes_tags_and_the_patch() {
    let (state, session) = seeded().await;
    let listed = list(&state, &session, "symbol=XAUUSD").await;
    let id = listed["trades"][0]["id"].as_str().unwrap().to_owned();

    let response = call(
        &state,
        request(
            Method::POST,
            &format!("/api/journal/trades/{id}/notes"),
            Some(json!({"bodyMd": "held through the news"})),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let note = json(response).await;

    let detail = json(
        call(
            &state,
            request(
                Method::GET,
                &format!("/api/journal/trades/{id}"),
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(detail["fills"].as_array().unwrap().len(), 2);
    assert_eq!(detail["notes"][0]["bodyMd"], "held through the news");
    assert_eq!(detail["tags"][0]["name"], "B");
    assert_eq!(detail["starred"], true);
    assert_eq!(detail["rating"], 4);
    assert_eq!(detail["entryAvg"], 2000.0);
    assert_eq!(
        detail["viewState"]["chartType"], "candlestick",
        "42.7: the chart state is frozen on the trade"
    );

    let delete = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/journal/notes/{}", note["id"].as_str().unwrap()),
            None,
            Some(&session),
        ),
    )
    .await;
    assert_eq!(delete.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_broker_trade_cannot_be_deleted() {
    let (state, session) = seeded().await;
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO trades (id, symbol, side, opened_at, status, tick_size, lots_total, \
         entry_avg, gross, commission, swap, net, source, created_at, updated_at, user_id) \
         VALUES ('broker-1', 'EURUSD', 'buy', 1, 'open', '0.0001', 1.0, 11000, 0, 0, 0, 0, \
         'broker', 1, 1, ?)",
    )
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("broker trade");

    let response = call(
        &state,
        request(
            Method::DELETE,
            "/api/journal/trades/broker-1",
            None,
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let manual = list(&state, &session, "source=manual&limit=1").await;
    let id = manual["trades"][0]["id"].as_str().unwrap();
    let response = call(
        &state,
        request(
            Method::DELETE,
            &format!("/api/journal/trades/{id}"),
            None,
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_read_token_reads_but_cannot_write() {
    let (state, session) = seeded().await;
    let plaintext = "ocd_readonly_token_for_the_journal_test_000000";
    let hash: String = Sha256::digest(plaintext.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // A token is minted with an owner (69.3); a row without one fails closed.
    let owner_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    sqlx::query(
        "INSERT INTO api_tokens (id, label, prefix, hash, scopes, created_at, user_id) \
         VALUES ('tok-1', 'Reader', 'ocd_read', ?, '[\"read\"]', 1, ?)",
    )
    .bind(&hash)
    .bind(owner_id)
    .execute(&state.pool)
    .await
    .expect("token");

    let read = call(
        &state,
        request(Method::GET, "/api/journal/trades", None, None).with_bearer(plaintext),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);

    let write = call(
        &state,
        request(
            Method::PATCH,
            &format!(
                "/api/journal/trades/{}",
                list(&state, &session, "limit=1").await["trades"][0]["id"]
                    .as_str()
                    .unwrap()
            ),
            Some(json!({"starred": true})),
            None,
        )
        .with_bearer(plaintext),
    )
    .await;
    assert_eq!(write.status(), StatusCode::FORBIDDEN);
}

/// A bearer header is how a scoped token authenticates.
trait Bearer {
    fn with_bearer(self, token: &str) -> Request<Body>;
}

impl Bearer for Request<Body> {
    fn with_bearer(mut self, token: &str) -> Request<Body> {
        self.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().expect("header"),
        );
        self
    }
}

#[tokio::test]
async fn stats_summarise_the_filtered_trades_and_group_them() {
    let (state, session) = seeded().await;
    let body = list(&state, &session, "").await;
    assert_eq!(body["total"], 5);

    let stats = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/stats?symbol=EURUSD",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    let stats = &stats["stats"];
    assert_eq!(stats["count"], 2, "the open trade is not counted");
    assert_eq!(stats["wins"], 1);
    assert_eq!(stats["losses"], 1);
    assert_eq!(stats["winRate"], 0.5);
    let number = |value: &Value| value.as_f64().expect("number");
    let near = |value: &Value, want: f64, field: &str| {
        assert!(
            (number(value) - want).abs() < 1e-6,
            "{field} is {value}, expected {want}"
        );
    };
    near(&stats["avgWin"], 500.0, "avgWin");
    near(&stats["avgLoss"], -500.0, "avgLoss");
    near(&stats["net"], 0.0, "net");
    near(&stats["profitFactor"], 1.0, "profitFactor");
    near(&stats["expectancy"], 0.0, "expectancy");
    near(&stats["maxDrawdown"], 500.0, "maxDrawdown");
    near(&stats["best"], 500.0, "best");
    near(&stats["worst"], -500.0, "worst");
    assert_eq!(stats["equity"].as_array().unwrap().len(), 2);

    let grouped = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/stats?groupBy=account",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(grouped["groupBy"], "account");
    let groups = grouped["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 3);
    let acc_a = groups
        .iter()
        .find(|group| group["key"] == "acc-a")
        .expect("acc-a");
    assert_eq!(acc_a["stats"]["count"], 2);
    assert_eq!(grouped["stats"]["count"], 4, "one trade is still open");

    let empty = json(
        call(
            &state,
            request(
                Method::GET,
                "/api/journal/stats?symbol=NAS100",
                None,
                Some(&session),
            ),
        )
        .await,
    )
    .await;
    assert_eq!(empty["stats"]["count"], 0);
    assert_eq!(empty["stats"]["net"], 0.0);
    assert_eq!(empty["stats"]["best"], Value::Null);
    assert!(empty["stats"]["equity"].as_array().unwrap().is_empty());

    let bad_group = call(
        &state,
        request(
            Method::GET,
            "/api/journal/stats?groupBy=colour",
            None,
            Some(&session),
        ),
    )
    .await;
    assert_eq!(bad_group.status(), StatusCode::BAD_REQUEST);
}

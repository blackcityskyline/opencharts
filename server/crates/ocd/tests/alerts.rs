//! The alert engine: index from kv, crossings from ticks, cooldown across a
//! restart, and the always-on interest set.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    alerts::{AlertEvent, Engine},
    app, db,
    oanda::Instrument,
    AppState, ServerEvent,
};
use serde_json::{json, Value};
use tokio::time::{timeout, Duration};
use tower::ServiceExt;

const KEY: &str = "oc_drawings_EURUSD";

/// The alert engine and the price stream share one symbol resolver.
fn learn(state: &AppState) {
    state.interest().set_instruments(&[Instrument {
        market_hours: None,
        name: "EUR_USD".to_owned(),
        kind: "CURRENCY".to_owned(),
        display_name: "EUR/USD".to_owned(),
        display_precision: 5,
        quote_currency: String::new(),
        margin_rate: 0.05,
    }]);
}

fn horizontal(alert_enabled: bool) -> String {
    json!([{
        "id": "h1",
        "type": "horizontal",
        "price": 1.2,
        "alertEnabled": alert_enabled,
        "color": "#fff",
    }])
    .to_string()
}

async fn store(state: &AppState, value: &str) {
    // Update-then-insert, not ON CONFLICT(key): `ensure_owner` rebuilds kv
    // with a per-user key once an owner exists (69.3).
    let updated = sqlx::query("UPDATE kv SET value = ?, rev = rev + 1 WHERE key = ?")
        .bind(value)
        .bind(KEY)
        .execute(&state.pool)
        .await
        .expect("kv seed");
    if updated.rows_affected() == 0 {
        sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
            .bind(KEY)
            .bind(value)
            .execute(&state.pool)
            .await
            .expect("kv seed");
    }
}

#[tokio::test]
async fn an_armed_drawing_joins_the_price_stream() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    store(&state, &horizontal(true)).await;

    let engine = Engine::load(state.clone(), vec![]).await.expect("engine");
    // `all()` is the stream's native set; the engine holds the terminal id.
    assert_eq!(engine_state_symbols(&state), vec!["EUR_USD".to_owned()]);

    // Disabling the alert takes the symbol back out.
    let mut engine = engine;
    store(&state, &horizontal(false)).await;
    engine
        .handle(ServerEvent::Kv {
            key: KEY.to_owned(),
            rev: 2,
            user_id: 1,
        })
        .await;
    assert!(engine_state_symbols(&state).is_empty());
}

#[tokio::test]
async fn a_crossing_is_stored_announced_and_cooled_down() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    store(&state, &horizontal(true)).await;
    let mut engine = Engine::load(state.clone(), vec![]).await.expect("engine");

    // First tick only primes the previous mid.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_000,
        })
        .await;

    let mut events = state.subscribe();
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.21,
            ask: 1.21,
            ts: 1_001,
        })
        .await;

    let alert = loop {
        let event = timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("alert in time")
            .expect("channel open");
        if matches!(event, ServerEvent::Alert { .. }) {
            break event;
        }
    };
    match alert {
        ServerEvent::Alert {
            symbol,
            kind,
            price,
            ts,
            message,
            ..
        } => {
            assert_eq!(symbol, "EURUSD");
            assert_eq!(kind, "horizontal");
            assert_eq!(price, 1.2);
            assert_eq!(ts, 1_001);
            // 70.3 batch D: the log uses the instrument decimals, like Telegram.
            assert_eq!(message, "EURUSD crossed horizontal at 1.20000");
        }
        other => panic!("expected alert, got {other:?}"),
    }

    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(stored, 1);

    // Inside the cooldown the same drawing stays quiet.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_020,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.21,
            ask: 1.21,
            ts: 1_021,
        })
        .await;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(stored, 1);

    // A restart reloads `fired_at` from SQLite, so it still does not re-fire.
    let mut reloaded = Engine::load(state.clone(), vec![])
        .await
        .expect("reloaded engine");
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_022,
        })
        .await;
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.21,
            ask: 1.21,
            ts: 1_023,
        })
        .await;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(stored, 1);

    // Past the cooldown it fires again.
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_050,
        })
        .await;
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".to_owned(),
            bid: 1.21,
            ask: 1.21,
            ts: 1_051,
        })
        .await;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(stored, 2);
}

#[tokio::test]
async fn other_symbols_and_keys_are_left_alone() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    store(&state, &horizontal(true)).await;
    let mut engine = Engine::load(state.clone(), vec![]).await.expect("engine");

    engine
        .handle(ServerEvent::Kv {
            key: "oc_indicators".to_owned(),
            rev: 1,
            user_id: 1,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "XAU_USD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_000,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "XAU_USD".to_owned(),
            bid: 1.21,
            ask: 1.21,
            ts: 1_001,
        })
        .await;

    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("count");
    assert_eq!(stored, 0);
}

fn engine_state_symbols(state: &AppState) -> Vec<String> {
    state.interest().all()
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
        .expect("pair")
        .strip_prefix("ocd_session=")
        .expect("cookie")
        .to_owned()
}

#[tokio::test]
async fn the_alert_log_is_newest_first_and_respects_the_limit() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    for (id, ts) in [("a", 1_000), ("b", 2_000), ("c", 3_000)] {
        sqlx::query(
            "INSERT INTO alert_events (drawing_id, symbol, kind, price, ts, message)
             VALUES (?, 'EURUSD', 'horizontal', 1.2, ?, ?)",
        )
        .bind(id)
        .bind(ts)
        .bind(format!("alert {id}"))
        .execute(&state.pool)
        .await
        .expect("seed");
    }

    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/alerts/events?limit=2",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    let events: Vec<AlertEvent> = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(
        events
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>(),
        ["alert c", "alert b"]
    );
}

#[tokio::test]
async fn the_alert_log_needs_a_session() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let response = call(
        &state,
        request(Method::GET, "/api/alerts/events", None, None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_armed_alert_fires_from_the_tick_bus_during_a_flood() {
    // The engine must not depend on tick volume: 100 000 ticks of other
    // symbols cannot drop the one symbol it armed (28.1).
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    store(&state, &horizontal(true)).await;
    let mut events = state.subscribe();
    ocd::alerts::spawn(state.clone(), vec![]);

    for _ in 0..200 {
        if engine_state_symbols(&state) == ["EUR_USD"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(engine_state_symbols(&state), ["EUR_USD"]);

    let tick = |instrument: &str, bid: f64, ts: i64| ServerEvent::Tick {
        instrument: instrument.to_owned(),
        bid,
        ask: bid,
        ts,
    };

    // Prime the previous mid, then give the engine a moment to observe it.
    state.announce(tick("EURUSD", 1.19, 1_000));
    tokio::time::sleep(Duration::from_millis(200)).await;

    for index in 0..100_000u64 {
        state.announce(tick(
            &format!("S{}", index % 12),
            1.0 + index as f64 * 1e-6,
            1_000 + index as i64,
        ));
        if index % 2_000 == 0 {
            tokio::task::yield_now().await;
        }
    }

    state.announce(tick("EURUSD", 1.21, 1_001));

    let alert = loop {
        let event = timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("alert in time")
            .expect("channel open");
        if matches!(&event, ServerEvent::Alert { symbol, .. } if symbol == "EURUSD") {
            break event;
        }
    };
    assert!(matches!(alert, ServerEvent::Alert { price, .. } if price == 1.2));
}

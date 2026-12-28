//! The alert engine: index from kv, crossings from ticks, cooldown across a
//! restart, and the always-on interest set.

mod support;
use support::{call, request};

use axum::{
    body::to_bytes,
    http::{Method, StatusCode},
};
use ocd::{
    alerts::{AlertEvent, Engine},
    db,
    oanda::Instrument,
    AppState, ServerEvent,
};
use serde_json::json;
use tokio::time::{timeout, Duration};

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

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    support::session_cookie(&response)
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

#[tokio::test]
async fn geometry_alerts_fire_for_each_shape_and_direction() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    let drawings = json!([
        {
            "id": "slope",
            "type": "trendline",
            "price": 1.0,
            "price2": 2.0,
            "time": 1_000,
            "time2": 3_000,
            "alertEnabled": true,
            "alertCondition": "crossUp"
        },
        {
            "id": "box",
            "type": "rectangle",
            "price": 1.20,
            "price2": 1.30,
            "time": 1_000,
            "time2": 3_000,
            "alertEnabled": true,
            "alertCondition": "enter"
        },
        {
            "id": "band",
            "type": "channel",
            "price": 1.30,
            "price2": 1.30,
            "time": 1_000,
            "time2": 3_000,
            "time3": 1_000,
            "price3": 1.20,
            "alertEnabled": true,
            "alertCondition": "leave"
        },
        {
            "id": "down",
            "type": "horizontal",
            "price": 1.20,
            "alertEnabled": true,
            "alertCondition": "crossDown"
        }
    ]);
    store(&state, &drawings.to_string()).await;
    let mut engine = Engine::load(state.clone(), vec![]).await.expect("engine");

    // Sloped line: at t=2000 the line is at 1.50. Up crosses, the later down
    // crossing must not fire because the condition is crossUp only.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.49,
            ask: 1.49,
            ts: 2_000,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.51,
            ask: 1.51,
            ts: 2_000,
        })
        .await;
    // Rectangle enter [1.20, 1.30]: from outside to inside.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.10,
            ask: 1.10,
            ts: 3_000,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.25,
            ask: 1.25,
            ts: 3_000,
        })
        .await;
    // Channel leave [1.20, 1.30]: from inside to outside. The horizontal 1.20
    // is crossed down from 1.25 to 1.35? no: 1.35 -> 1.15 would cross both;
    // use a separate tick sequence where 1.25 -> 1.35 only leaves the channel.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.25,
            ask: 1.25,
            ts: 4_000,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.35,
            ask: 1.35,
            ts: 4_000,
        })
        .await;
    // Horizontal cross down: 1.31 -> 1.15 passes down through 1.20.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.31,
            ask: 1.31,
            ts: 5_000,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EURUSD".into(),
            bid: 1.15,
            ask: 1.15,
            ts: 5_000,
        })
        .await;

    let rows: Vec<(String, String, f64)> =
        sqlx::query_as("SELECT drawing_id, condition, price FROM alert_events ORDER BY id")
            .fetch_all(&state.pool)
            .await
            .expect("alert rows");
    let ids: Vec<&str> = rows.iter().map(|row| row.0.as_str()).collect();
    assert!(ids.contains(&"slope"), "sloped line did not fire: {rows:?}");
    assert!(
        ids.contains(&"box"),
        "rectangle enter did not fire: {rows:?}"
    );
    assert!(
        ids.contains(&"band"),
        "channel leave did not fire: {rows:?}"
    );
    assert!(ids.contains(&"down"), "crossDown did not fire: {rows:?}");
    let slope = rows.iter().find(|row| row.0 == "slope").expect("slope row");
    assert_eq!(slope.1, "crossUp");
    assert!((slope.2 - 1.5).abs() < 1e-9, "{slope:?}");
    let rect_row = rows.iter().find(|row| row.0 == "box").expect("box row");
    assert_eq!(rect_row.1, "enter");
    let band = rows.iter().find(|row| row.0 == "band").expect("band row");
    assert_eq!(band.1, "leave");
    let down = rows.iter().find(|row| row.0 == "down").expect("down row");
    assert_eq!(down.1, "crossDown");
    assert_eq!(
        rows.iter().filter(|row| row.0 == "slope").count(),
        1,
        "a crossUp alert fired on the down crossing too: {rows:?}"
    );
}

#[tokio::test]
async fn preview_matches_a_hand_count_and_does_not_fire_alerts() {
    let start = 1_704_067_200i64;
    let state =
        AppState::new(db::open_memory().await.expect("db"), "secret").with_clock(start + 600);
    let closes = [1.19, 1.21, 1.19, 1.21, 1.19, 1.19];
    let bars: Vec<ocd::archive::Candle> = closes
        .iter()
        .enumerate()
        .map(|(index, close)| ocd::archive::Candle {
            time: start + index as i64 * 60,
            open: *close,
            high: close + 0.01,
            low: close - 0.01,
            close: *close,
            volume: 1.0,
        })
        .collect();
    ocd::archive::Archive::new(state.pool.clone())
        .write_m1("oanda", "EURUSD", "0.0001", &bars)
        .await
        .expect("archive");
    let session = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/alerts/preview",
            Some(json!({
                "symbol": "EURUSD",
                "days": 1,
                "drawing": {
                    "id": "h1",
                    "type": "horizontal",
                    "price": 1.20,
                    "alertEnabled": false
                }
            })),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let payload: Value = support::body(response).await;
    assert_eq!(payload["count"], json!(4), "{payload}");
    assert_eq!(
        payload["events"].as_array().map(Vec::len),
        Some(4),
        "{payload}"
    );
    assert_eq!(payload["bars"], json!(6), "{payload}");
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM alert_events")
        .fetch_one(&state.pool)
        .await
        .expect("events");
    assert_eq!(stored, 0, "a preview must not create alert events");
}

#[tokio::test]
async fn alert_history_is_filtered_per_alert() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let user = login(&state).await;
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users ORDER BY id LIMIT 1")
        .fetch_one(&state.pool)
        .await
        .expect("owner");
    for (drawing, ts, message) in [
        ("d1", 1_000, "first"),
        ("d2", 2_000, "second"),
        ("d1", 3_000, "third"),
    ] {
        sqlx::query(
            "INSERT INTO alert_events (drawing_id, symbol, kind, price, ts, message, user_id, condition)
             VALUES (?, 'EURUSD', 'horizontal', 1.2, ?, ?, ?, 'crossUp')",
        )
        .bind(drawing)
        .bind(ts)
        .bind(message)
        .bind(user_id)
        .execute(&state.pool)
        .await
        .expect("seed event");
    }
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/alerts/events?drawingId=d1",
            None,
            Some(&user),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let events: Value = support::body(response).await;
    let rows = events.as_array().expect("array");
    assert_eq!(rows.len(), 2, "{events}");
    assert!(
        rows.iter().all(|row| row["drawingId"] == json!("d1")),
        "{events}"
    );
    assert_eq!(rows[0]["condition"], json!("crossUp"), "{events}");
    assert_eq!(rows[0]["message"], json!("third"), "{events}");
}

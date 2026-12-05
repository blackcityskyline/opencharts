//! The alert engine: index from kv, crossings from ticks, cooldown across a
//! restart, and the always-on interest set.

use ocd::{alerts::Engine, db, AppState, ServerEvent};
use serde_json::json;
use tokio::time::{timeout, Duration};

const KEY: &str = "oc_drawings_EURUSD";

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
    sqlx::query(
        "INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, rev = rev + 1",
    )
    .bind(KEY)
    .bind(value)
    .execute(&state.pool)
    .await
    .expect("kv seed");
}

#[tokio::test]
async fn an_armed_drawing_joins_the_price_stream() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    store(&state, &horizontal(true)).await;

    let engine = Engine::load(state.clone()).await.expect("engine");
    assert_eq!(engine_state_symbols(&state), vec!["EUR_USD".to_owned()]);

    // Disabling the alert takes the symbol back out.
    let mut engine = engine;
    store(&state, &horizontal(false)).await;
    engine
        .handle(ServerEvent::Kv {
            key: KEY.to_owned(),
            rev: 2,
        })
        .await;
    assert!(engine_state_symbols(&state).is_empty());
}

#[tokio::test]
async fn a_crossing_is_stored_announced_and_cooled_down() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    store(&state, &horizontal(true)).await;
    let mut engine = Engine::load(state.clone()).await.expect("engine");

    // First tick only primes the previous mid.
    engine
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_000,
        })
        .await;

    let mut events = state.subscribe();
    engine
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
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
            assert_eq!(message, "EURUSD crossed horizontal at 1.2");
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
            instrument: "EUR_USD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_020,
        })
        .await;
    engine
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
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
    let mut reloaded = Engine::load(state.clone()).await.expect("reloaded engine");
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_022,
        })
        .await;
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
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
            instrument: "EUR_USD".to_owned(),
            bid: 1.19,
            ask: 1.19,
            ts: 1_050,
        })
        .await;
    reloaded
        .handle(ServerEvent::Tick {
            instrument: "EUR_USD".to_owned(),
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
    let mut engine = Engine::load(state.clone()).await.expect("engine");

    engine
        .handle(ServerEvent::Kv {
            key: "oc_indicators".to_owned(),
            rev: 1,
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

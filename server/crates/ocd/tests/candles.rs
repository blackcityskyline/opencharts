//! M1 cache warmup waits for the background instrument fetch (24.4): the old
//! naming-rule fallback is gone, so a symbol must resolve through the list.

use std::time::Duration;

use axum::{routing::get, Json, Router};
use ocd::{
    db,
    oanda::{Instrument, OandaClient, OandaEnv},
    AppState,
};
use serde_json::{json, Value};

async fn candles() -> Json<Value> {
    Json(json!({
        "candles": [{
            "time": "2024-01-01T00:01:00.000000000Z",
            "mid": { "o": "1.0", "h": "1.1", "l": "0.9", "c": "1.05" },
            "volume": 10,
            "complete": true
        }]
    }))
}

#[tokio::test]
async fn the_backfill_waits_for_the_instrument_list() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/v3/instruments/{instrument}/candles", get(candles)),
        )
        .await
        .expect("serve");
    });

    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let client = OandaClient::new("token", "account", OandaEnv::Practice)
        .with_base(format!("http://{addr}"));
    ocd::candles::spawn(client, state.clone(), vec!["WTICOUSD".to_owned()]);

    // Without the list `WTICOUSD` has no instrument: nothing may be fetched.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        ocd::candles::last_time(&state.pool, "WTICO_USD")
            .await
            .expect("cache read"),
        None
    );

    state.interest().set_instruments(&[Instrument {
        market_hours: None,
        name: "WTICO_USD".to_owned(),
        kind: "CFD".to_owned(),
        display_name: "West Texas Oil".to_owned(),
        display_precision: 2,
        quote_currency: String::new(),
        margin_rate: 0.1,
    }]);

    let mut last = None;
    for _ in 0..100 {
        last = ocd::candles::last_time(&state.pool, "WTICO_USD")
            .await
            .expect("cache read");
        if last.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        last,
        Some(1_704_067_260),
        "the resolved instrument was backfilled"
    );
}

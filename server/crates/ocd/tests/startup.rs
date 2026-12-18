//! Startup ordering (docs/ROADMAP.md → 26.2): one venue's instrument list
//! landing must not be mistaken for readiness for every venue. The FX drawing
//! and the M1 backfill both need the OANDA list, which may arrive later.

use std::{net::SocketAddr, time::Duration};

use ocd::{
    alerts, candles, db,
    oanda::{Instrument, OandaClient, OandaEnv},
    pricing::Interest,
    source::SourceId,
    AppState,
};
use serde_json::json;
use tokio::time::timeout;

const OANDA_CANDLES: &str = include_str!("../../../fixtures/oanda-eurusd-m15.json");

/// An OANDA stand-in: every request gets the captured M15 reply.
async fn mock_oanda() -> SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{OANDA_CANDLES}",
                    OANDA_CANDLES.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    addr
}

fn instrument(name: &str, kind: &str) -> Instrument {
    Instrument {
        market_hours: None,
        name: name.to_owned(),
        kind: kind.to_owned(),
        display_name: name.replace('_', "/"),
        display_precision: 5,
        quote_currency: String::new(),
        margin_rate: 0.05,
    }
}

async fn store_drawing(state: &AppState, key: &str) {
    sqlx::query("INSERT INTO kv (key, value, rev, updated_at) VALUES (?, ?, 1, 0)")
        .bind(key)
        .bind(
            json!([{
                "id": "h1",
                "type": "horizontal",
                "price": 1.2,
                "alertEnabled": true,
            }])
            .to_string(),
        )
        .execute(&state.pool)
        .await
        .expect("kv seed");
}

async fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    let ok = timeout(Duration::from_secs(5), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(ok.is_ok(), "{what}");
}

async fn cached_bars(state: &AppState) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM candles WHERE instrument = 'EUR_USD'")
        .fetch_one(&state.pool)
        .await
        .expect("count")
}

#[tokio::test]
async fn a_late_oanda_list_still_arms_the_fx_drawing_and_backfills() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    // No `OCD_SYMBOLS` here: only the alert engine can put EUR_USD in the
    // stream, so `all()` is exactly "the drawing is armed".
    store_drawing(&state, "oc_drawings_EURUSD").await;

    // Binance answers first; OANDA is still connecting.
    state
        .interest()
        .set_source_instruments(SourceId::BinanceSpot, &[instrument("ETHUSDT", "CRYPTO")]);

    alerts::spawn(state.clone(), Vec::new());
    let client = OandaClient::new("token", "account", OandaEnv::Practice)
        .with_base(format!("http://{}", mock_oanda().await));
    candles::spawn(client, state.clone(), vec!["EURUSD".to_owned()]);

    // Give the startup tasks a moment: they must not treat the Binance list as
    // their own readiness signal.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(cached_bars(&state).await, 0);
    let interest: Interest = state.interest();
    assert!(
        interest.all().is_empty(),
        "nothing armed before OANDA lands"
    );

    state
        .interest()
        .set_source_instruments(SourceId::Oanda, &[instrument("EUR_USD", "CURRENCY")]);

    // 200 ms later the drawing is armed …
    wait_until("the FX drawing is armed", || interest.all() == ["EUR_USD"]).await;
    // … and the M1 backfill ran against the late list.
    let backfilled = timeout(Duration::from_secs(5), async {
        while cached_bars(&state).await == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(backfilled.is_ok(), "the M1 backfill stored bars");
}

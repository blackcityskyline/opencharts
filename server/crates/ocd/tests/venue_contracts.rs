//! 54.3 — contract checks every market-data client must keep passing.
//!
//! The recorded replies live in `server/fixtures/` and are replayed by the
//! parser tests in `venues.rs`, `market.rs` and `ctrader.rs`. This file pins the
//! three failure behaviours that those happy-path replays cannot show:
//!
//! - a malformed stream frame is skipped, not a panic or a dead socket;
//! - a rate-limited REST reply is an `Err` that names the status, so the
//!   supervisor reports it instead of treating an error body as data;
//! - a cTrader rate limit and an expired access token take different paths
//!   (wait vs refresh), because confusing them either spins or logs the owner
//!   out.
//!
//! Reconnect is source-agnostic: `pricing.rs` pins the supervisor reconnect and
//! `streams.rs` pins it on a real Binance/Bybit socket; `ctrader.rs` pins the
//! in-protocol retry.
//!
//! The age of every fixture is checked by `scripts/check-venue-fixtures.mjs`.

use std::net::SocketAddr;

use axum::Router;
use ocd::{
    binance::{BinanceClient, BinanceStream},
    bybit::{BybitClient, BybitStream},
    ctrader::{Credentials, CtraderSource, Env, Tokens},
    oanda::{OandaClient, OandaEnv},
    pricing::{OandaPricing, PriceSource},
};
use tokio::net::TcpListener;

/// A venue that refuses every request with the rate-limit status.
async fn rate_limited() -> SocketAddr {
    let app = Router::new()
        .fallback(|| async { (axum::http::StatusCode::TOO_MANY_REQUESTS, "slow down") });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    addr
}

#[test]
fn a_malformed_stream_frame_is_ignored_by_every_venue() {
    // Binance combined frame, the shape `parse_tick` unwraps.
    let binance = BinanceStream::spot();
    assert!(binance.parse("{not json").is_none());
    assert!(binance.parse("42").is_none());
    assert!(
        PriceSource::parse(&binance, r#"{"data":{"s":"BTCUSDT","b":"1.1","a":"1.2"}}"#).is_some()
    );

    let bybit = BybitStream::linear();
    assert!(PriceSource::parse(&bybit, "").is_none());
    assert!(PriceSource::parse(&bybit, r#"{"s":"BTCUSDT"}"#).is_none());
    assert!(PriceSource::parse(&bybit, r#"{"s":"BTCUSDT","b":"1.1","a":"1.2"}"#).is_some());

    let oanda = OandaPricing::new("token", "account", OandaEnv::Practice);
    assert!(PriceSource::parse(&oanda, "PING").is_none());
    assert!(PriceSource::parse(&oanda, r#"{"type":"HEARTBEAT"}"#).is_none());
    assert!(PriceSource::parse(
        &oanda,
        r#"{"type":"PRICE","instrument":"EUR_USD","bids":[{"price":"1.1"}],"asks":[{"price":"1.2"}]}"#
    )
    .is_some());

    let ctrader = CtraderSource::new(
        Credentials {
            client_id: "client".to_owned(),
            client_secret: "secret".to_owned(),
            tokens: Tokens::default(),
            environment: Env::Demo,
            login: None,
            account_id: None,
            expires_at: None,
        },
        "ws://127.0.0.1:1",
    );
    assert!(PriceSource::parse(&ctrader, "{}").is_none());
    assert!(PriceSource::parse(&ctrader, r#"{"bid":"1.1","ask":"1.2"}"#).is_none());
    assert!(PriceSource::parse(
        &ctrader,
        r#"{"instrument":"EURUSD","bid":1.1,"ask":1.2,"ts":5}"#
    )
    .is_some());
}

#[tokio::test]
async fn a_rate_limited_reply_is_an_error_on_every_rest_client() {
    let addr = rate_limited().await;

    let oanda = OandaClient::new("token", "account", OandaEnv::Practice)
        .with_base(format!("http://{addr}"));
    let error = oanda.instruments().await.expect_err("429 is not data");
    assert!(error.to_string().contains("429"), "{error}");

    let binance = BinanceClient::spot().with_base(format!("http://{addr}"));
    let error = binance.instruments().await.expect_err("429 is not data");
    assert!(error.contains("429"), "{error}");

    let bybit = BybitClient::linear().with_base(format!("http://{addr}"));
    let error = bybit.instruments().await.expect_err("429 is not data");
    assert!(error.contains("429"), "{error}");
}

#[test]
fn a_ctrader_rate_limit_is_not_an_expired_token() {
    let limited = ocd::ctrader::Error::Refused {
        code: "BLOCKED_PAYLOAD_TYPE".to_owned(),
        description: "payload is blocked for this account".to_owned(),
    };
    assert!(limited.is_rate_limited());
    assert!(!limited.is_token_expired());

    let expired = ocd::ctrader::Error::Refused {
        code: "CH_ACCESS_TOKEN_INVALID".to_owned(),
        description: String::new(),
    };
    assert!(expired.is_token_expired());
    assert!(!expired.is_rate_limited());
}

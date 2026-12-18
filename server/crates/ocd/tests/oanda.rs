//! Shared OANDA golden cases: the same `server/fixtures/oanda.json` is read by
//! `src/__tests__/oanda-adapter.test.ts`, so the Rust proxy and the browser
//! adapter cannot drift.

use ocd::{
    oanda::{
        candle_plan, from_instrument, instrument_category, oanda_candle, price_tick_size, symbols,
        to_epoch_seconds, trim_candles, CandleRequest, Instrument, OandaClient, OandaEnv,
        RawCandle,
    },
    pricing::Interest,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fixture {
    symbols: Vec<SymbolCase>,
    round_trip: Vec<String>,
    timestamps: Vec<TimestampCase>,
    candles: Vec<CandleCase>,
    instruments: Vec<Instrument>,
    categories: Vec<CategoryCase>,
    universe: Universe,
    tick_sizes: Vec<TickCase>,
    paging: Paging,
}

#[derive(Deserialize)]
struct SymbolCase {
    symbol: String,
    instrument: String,
}

#[derive(Deserialize)]
struct TimestampCase {
    rfc3339: String,
    seconds: i64,
}

#[derive(Deserialize)]
struct CandleCase {
    raw: RawCandle,
    expected: ocd::oanda::Candle,
}

#[derive(Deserialize)]
struct CategoryCase {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    category: String,
}

#[derive(Deserialize)]
struct Universe {
    names: Vec<String>,
    categories: Vec<String>,
}

#[derive(Deserialize)]
struct TickCase {
    decimals: u32,
    value: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paging {
    scroll_back: ScrollBack,
    trim: Trim,
    unsupported: Unsupported,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScrollBack {
    timeframe: String,
    limit: usize,
    from_ms: i64,
    to_ms: i64,
    rows: Vec<RawCandle>,
    expect: QueryExpect,
}

#[derive(Deserialize)]
struct QueryExpect {
    granularity: String,
    count: String,
    from: bool,
    to: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Trim {
    timeframe: String,
    from_ms: i64,
    to_ms: i64,
    rows: Vec<RawCandle>,
    expect_closes: Vec<f64>,
}

#[derive(Deserialize)]
struct Unsupported {
    timeframe: String,
}

fn base_instrument(symbol: &str) -> String {
    resolver(["EUR_USD".to_owned()])
        .instrument(symbol)
        .expect("resolved")
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("../../../fixtures/oanda.json")).expect("fixture parses")
}

/// The one resolver every endpoint uses, loaded with the fixture's universe.
fn resolver(names: impl IntoIterator<Item = String>) -> Interest {
    let instruments: Vec<Instrument> = names
        .into_iter()
        .map(|name| Instrument {
            market_hours: None,
            display_name: from_instrument(&name),
            kind: "CURRENCY".to_owned(),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.0,
            name,
        })
        .collect();
    let interest = Interest::default();
    interest.set_instruments(&instruments);
    interest
}

#[test]
fn symbol_mapping_matches_the_browser() {
    let fixture = fixture();
    let names = fixture
        .instruments
        .iter()
        .map(|instrument| instrument.name.clone())
        .chain(fixture.symbols.iter().map(|case| case.instrument.clone()))
        .chain(fixture.round_trip.iter().cloned());
    let interest = resolver(names);

    for case in &fixture.symbols {
        assert_eq!(
            interest.instrument(&case.symbol).as_deref(),
            Some(case.instrument.as_str())
        );
    }
    for instrument in &fixture.round_trip {
        assert_eq!(
            interest.instrument(&from_instrument(instrument)).as_deref(),
            Some(instrument.as_str())
        );
    }
}

#[tokio::test]
async fn the_instrument_list_is_retried_until_it_arrives() {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };

    use axum::{
        extract::State, http::StatusCode, response::IntoResponse, routing::get, Json, Router,
    };

    #[derive(Clone)]
    struct Mock(Arc<AtomicUsize>);

    async fn instruments(State(mock): State<Mock>) -> axum::response::Response {
        if mock.0.fetch_add(1, Ordering::SeqCst) == 0 {
            return (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response();
        }
        Json(serde_json::json!({
            "instruments": [{
                "name": "DE30_EUR",
                "type": "CFD",
                "displayName": "Germany 40",
                "displayPrecision": 1,
                "marginRate": "0.05"
            }]
        }))
        .into_response()
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let calls = Arc::new(AtomicUsize::new(0));
    let served = Router::new()
        .route("/v3/accounts/{account}/instruments", get(instruments))
        .with_state(Mock(calls.clone()));
    tokio::spawn(async move {
        axum::serve(listener, served).await.expect("serve");
    });

    let client = OandaClient::new("token", "account", OandaEnv::Practice)
        .with_base(format!("http://{addr}"));
    let interest = Interest::default();
    interest.set_base(["DE30EUR".to_owned()]);
    assert!(interest.all().is_empty(), "no fallback before the list");

    let source = ocd::source::OandaSource::new(client);
    ocd::pricing::learn_instruments(
        &source,
        &interest,
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .await;

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(interest.all(), ["DE30_EUR"]);
}

#[tokio::test]
async fn a_stream_request_without_headers_times_out() {
    use std::time::Duration;

    use ocd::pricing::{OandaPricing, PriceSource};

    // Accepts the TCP connection and never writes a response header.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.expect("accept");
            tokio::spawn(async move {
                let _held = stream;
                std::future::pending::<()>().await;
            });
        }
    });

    let source = OandaPricing::new("token", "account", OandaEnv::Practice)
        .with_base(format!("http://{addr}"))
        .with_connect_timeout(Duration::from_millis(50));

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        source.connect(vec!["EUR_USD".to_owned()]),
    )
    .await
    .expect("the request must not hang without headers");
    assert!(result.is_err(), "a silent stream is a reconnect");
}

#[test]
fn timestamps_truncate_nanoseconds() {
    for case in &fixture().timestamps {
        assert_eq!(to_epoch_seconds(&case.rfc3339), Some(case.seconds));
    }
}

#[test]
fn candles_keep_ohlc_and_volume_as_numbers() {
    for case in &fixture().candles {
        assert_eq!(oanda_candle(&case.raw), Some(case.expected.clone()));
    }
}

#[test]
fn instruments_group_and_sort_like_the_browser() {
    let fixture = fixture();
    for case in &fixture.categories {
        assert_eq!(instrument_category(&case.name, &case.kind), case.category);
    }

    let symbols = symbols(&fixture.instruments);
    assert_eq!(
        symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        fixture.universe.names
    );
    assert_eq!(
        symbols
            .iter()
            .map(|s| s.category.as_str())
            .collect::<Vec<_>>(),
        fixture.universe.categories
    );
}

#[test]
fn tick_size_is_the_decimal_value() {
    for case in &fixture().tick_sizes {
        assert_eq!(price_tick_size(case.decimals), case.value);
    }
}

#[test]
fn scroll_back_asks_for_to_and_count_only() {
    let paging = fixture().paging;
    let case = paging.scroll_back;
    let request = CandleRequest {
        instrument: base_instrument("EURUSD"),
        timeframe: case.timeframe,
        limit: Some(case.limit),
        from_ms: Some(case.from_ms),
        to_ms: Some(case.to_ms),
    };

    let plan = candle_plan(&request).expect("served timeframe");
    assert_eq!(plan.instrument, "EUR_USD");
    assert!(plan
        .query
        .contains(&format!("granularity={}", case.expect.granularity)));
    assert!(plan.query.contains(&format!("count={}", case.expect.count)));
    assert_eq!(plan.query.contains("from="), case.expect.from);
    assert_eq!(plan.query.contains("to="), case.expect.to);

    // The fixture's bar is inside the requested window, so it survives.
    let parsed = case.rows.iter().filter_map(oanda_candle);
    assert_eq!(
        trim_candles(parsed, Some(case.from_ms), Some(case.to_ms)).len(),
        1
    );
}

#[test]
fn the_answer_is_trimmed_to_the_requested_window() {
    let case = fixture().paging.trim;
    let request = CandleRequest {
        instrument: base_instrument("EURUSD"),
        timeframe: case.timeframe,
        limit: None,
        from_ms: Some(case.from_ms),
        to_ms: Some(case.to_ms),
    };
    let plan = candle_plan(&request).expect("served timeframe");
    let parsed = case.rows.iter().filter_map(oanda_candle);
    let closes: Vec<f64> = trim_candles(parsed, plan.from_ms, plan.to_ms)
        .iter()
        .map(|candle| candle.close)
        .collect();
    assert_eq!(closes, case.expect_closes);
}

#[test]
fn an_unserved_timeframe_makes_no_request() {
    let request = CandleRequest {
        instrument: base_instrument("EURUSD"),
        timeframe: fixture().paging.unsupported.timeframe,
        ..CandleRequest::default()
    };
    assert!(candle_plan(&request).is_none());
}

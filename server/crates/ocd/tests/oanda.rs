//! Shared OANDA golden cases: the same `server/fixtures/oanda.json` is read by
//! `src/__tests__/oanda-adapter.test.ts`, so the Rust proxy and the browser
//! adapter cannot drift.

use ocd::oanda::{
    candle_plan, from_instrument, instrument_category, oanda_candle, price_tick_size, symbols,
    to_epoch_seconds, to_instrument, trim_candles, CandleRequest, Instrument, RawCandle,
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

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("../../../fixtures/oanda.json")).expect("fixture parses")
}

#[test]
fn symbol_mapping_matches_the_browser() {
    let fixture = fixture();
    for case in &fixture.symbols {
        assert_eq!(to_instrument(&case.symbol), case.instrument);
    }
    for instrument in &fixture.round_trip {
        assert_eq!(to_instrument(&from_instrument(instrument)), *instrument);
    }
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
        symbol: "EURUSD".to_owned(),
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
        symbol: "EURUSD".to_owned(),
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
        symbol: "EURUSD".to_owned(),
        timeframe: fixture().paging.unsupported.timeframe,
        ..CandleRequest::default()
    };
    assert!(candle_plan(&request).is_none());
}

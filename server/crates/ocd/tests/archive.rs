//! 38.2 — the M1 archive, its aggregation and its endpoints.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    app,
    archive::{Archive, BackfillConfig, Candle, Timeframe},
    db, AppState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower::ServiceExt;

#[derive(Deserialize)]
struct Fixture {
    #[serde(rename = "tickSize")]
    tick_size: String,
    bars: Vec<RawBar>,
}

#[derive(Deserialize)]
struct RawBar {
    ts: i64,
    open: String,
    high: String,
    low: String,
    close: String,
    volume: String,
}

fn fixture(json: &str) -> Vec<Candle> {
    let parsed: Fixture = serde_json::from_str(json).expect("fixture");
    parsed
        .bars
        .into_iter()
        .map(|bar| Candle {
            time: bar.ts,
            open: bar.open.parse().expect("open"),
            high: bar.high.parse().expect("high"),
            low: bar.low.parse().expect("low"),
            close: bar.close.parse().expect("close"),
            volume: bar.volume.parse().expect("volume"),
        })
        .collect()
}

fn tick_size(json: &str) -> String {
    let parsed: Fixture = serde_json::from_str(json).expect("fixture");
    parsed.tick_size
}

const M1: &str = include_str!("../../../fixtures/archive/btcusdt-m1.json");
const M5: &str = include_str!("../../../fixtures/archive/btcusdt-m5.json");

fn archive(pool: sqlx::SqlitePool) -> Archive {
    Archive::new(pool)
}

#[tokio::test]
async fn an_hour_of_m1_folds_into_the_real_binance_m5() {
    let archive = archive(db::open_memory().await.expect("db"));
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    let from = m1.first().expect("bars").time;
    let to = m1.last().expect("bars").time + 60;
    archive
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("write");

    let got = archive
        .read("binance", "BTCUSDT", from, to, Timeframe::M5)
        .await
        .expect("read");
    let expected = fixture(M5);
    assert_eq!(got.len(), expected.len());
    for (bar, want) in got.iter().zip(expected.iter()) {
        assert_eq!(bar.time, want.time);
        assert_eq!(bar.open, want.open, "open at {}", bar.time);
        assert_eq!(bar.high, want.high, "high at {}", bar.time);
        assert_eq!(bar.low, want.low, "low at {}", bar.time);
        assert_eq!(bar.close, want.close, "close at {}", bar.time);
        assert!(
            (bar.volume - want.volume).abs() < 1e-6,
            "volume at {}: {} vs {}",
            bar.time,
            bar.volume,
            want.volume
        );
    }
}

#[tokio::test]
async fn writing_the_same_minute_twice_keeps_one_row() {
    let pool = db::open_memory().await.expect("db");
    let archive = Archive::new(pool.clone());
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    archive
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("first write");
    archive
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("second write");

    let got = archive
        .read(
            "binance",
            "BTCUSDT",
            m1[0].time,
            m1[0].time + 3600,
            Timeframe::M1,
        )
        .await
        .expect("read");
    assert_eq!(got.len(), 60);
    let rows: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_candles")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(rows.0, 60);
    // The counter the status endpoint reads must not grow on a rewrite.
    let counted: (i64,) = sqlx::query_as(
        "SELECT rows FROM archive_counts WHERE source = 'binance' AND symbol = 'BTCUSDT'",
    )
    .fetch_one(&pool)
    .await
    .expect("counter");
    assert_eq!(counted.0, 60);
}

#[tokio::test]
async fn gaps_are_the_holes_between_ranges() {
    let archive = archive(db::open_memory().await.expect("db"));
    archive
        .mark_range("binance", "BTCUSDT", 0, 600)
        .await
        .expect("first range");
    archive
        .mark_range("binance", "BTCUSDT", 900, 1_200)
        .await
        .expect("second range");
    // Touching ranges merge instead of looking like a gap.
    archive
        .mark_range("binance", "BTCUSDT", 600, 900)
        .await
        .expect("fill");

    assert_eq!(
        archive.ranges("binance", "BTCUSDT").await.expect("ranges"),
        vec![(0, 1_200)]
    );
    assert!(archive
        .gaps("binance", "BTCUSDT", None, None)
        .await
        .expect("gaps")
        .is_empty());

    archive
        .mark_range("binance", "BTCUSDT", 1_500, 1_800)
        .await
        .expect("third range");
    assert_eq!(
        archive
            .gaps("binance", "BTCUSDT", None, None)
            .await
            .expect("gaps"),
        vec![(1_200, 1_500)]
    );
    assert_eq!(
        archive
            .gaps("binance", "BTCUSDT", Some(1_000), Some(1_700))
            .await
            .expect("bounded gaps"),
        vec![(1_200, 1_500)]
    );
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

#[tokio::test]
async fn the_endpoints_require_a_session_and_serve_the_archive() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let archive = Archive::new(pool);
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    archive
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("write");
    let from = m1[0].time;
    let to = m1[59].time + 60;

    let unauthorized = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/candles?symbol=binance:BTCUSDT&from={from}&to={to}&tf=M5"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let token = login(&state).await;
    let served = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/candles?symbol=binance:BTCUSDT&from={from}&to={to}&tf=M5"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(served.status(), StatusCode::OK);
    let bars = json(served).await;
    assert_eq!(bars.as_array().expect("bars").len(), 12);
    assert_eq!(bars[0]["time"], from);
    assert_eq!(bars[0]["open"], fixture(M5)[0].open);

    let bad_tf = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/candles?symbol=binance:BTCUSDT&from={from}&to={to}&tf=H3"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(bad_tf.status(), StatusCode::BAD_REQUEST);

    let gaps = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/gaps?symbol=binance:BTCUSDT&from={from}&to={to}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(gaps.status(), StatusCode::OK);
    // Nothing was marked complete, so the whole requested window is a gap.
    assert_eq!(json(gaps).await, json!([{ "from": from, "to": to }]));
}

/// 57.8: the rows are written under the terminal id (`NAS100USD`) and the
/// chart asks with the configured spelling (`NAS100_USD`); the read edge
/// resolves it, so the archive answers the name the configuration uses.
#[tokio::test]
async fn an_aliased_symbol_reads_back_under_its_configured_name() {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    Archive::new(pool)
        .write_m1("oanda", "NAS100USD", &tick, &m1)
        .await
        .expect("write");
    let from = m1[0].time;
    let to = m1[59].time + 60;
    let token = login(&state).await;

    let response = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/candles?symbol=NAS100_USD&from={from}&to={to}&tf=M5"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bars = json(response).await;
    assert_eq!(bars.as_array().expect("bars").len(), 12);
    assert_eq!(bars[0]["time"], from);

    let gaps = call(
        &state,
        request(
            Method::GET,
            &format!("/api/archive/gaps?symbol=NAS100_USD&from={from}&to={to}"),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(gaps.status(), StatusCode::OK);
}

#[tokio::test]
async fn status_reports_coverage_rows_and_database_size() {
    let pool = db::open_memory().await.expect("db");
    let config = BackfillConfig {
        symbols: vec!["binance:BTCUSDT".to_owned()],
        // Wide enough to contain the captured hour with a hole on both sides.
        days: 3_650,
        ..BackfillConfig::default()
    };
    let state = AppState::new(pool.clone(), "secret").with_archive(config);
    let archive = Archive::new(pool);
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    let from = m1[0].time;
    let to = from + 3_600;
    archive
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("write");
    archive
        .mark_range("binance", "BTCUSDT", from, to)
        .await
        .expect("range");

    let token = login(&state).await;
    let response = call(
        &state,
        request(Method::GET, "/api/archive/status", None, Some(&token)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert!(body["dbBytes"].as_i64().expect("dbBytes") > 0);
    let symbol = &body["symbols"][0];
    assert_eq!(symbol["symbol"], "binance:BTCUSDT");
    assert_eq!(symbol["rows"], 60);
    assert_eq!(symbol["from"], from);
    assert_eq!(symbol["to"], to);
    // One range in the middle of the year-long window: a hole before and after.
    assert_eq!(symbol["gaps"], 2);
    // 40.1: the integrity check has not run in this test, so it reports zero
    // samples and no time.
    assert_eq!(symbol["checked"], 0);
    assert_eq!(symbol["mismatches"], 0);
    assert_eq!(symbol["lastCheck"], Value::Null);
}

#[tokio::test]
async fn the_archive_set_starts_jobs_and_purge_drops_rows() {
    let pool = db::open_memory().await.expect("db");
    let config = BackfillConfig {
        symbols: vec!["binance:BTCUSDT".to_owned()],
        days: 30,
        ..BackfillConfig::default()
    };
    let state = AppState::new(pool.clone(), "secret").with_archive(config);
    let m1 = fixture(M1);
    let tick = tick_size(M1);
    Archive::new(pool.clone())
        .write_m1("binance", "BTCUSDT", &tick, &m1)
        .await
        .expect("write");
    let token = login(&state).await;

    // A deeper window and a new symbol: both visible as `set` jobs at once.
    let response = call(
        &state,
        request(
            Method::PUT,
            "/api/archive/symbols",
            Some(json!({ "symbols": [
                { "symbol": "binance:BTCUSDT", "days": 3650 },
                { "symbol": "EURUSD", "days": 7 }
            ] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    let symbols = body["symbols"].as_array().expect("symbols");
    assert_eq!(symbols.len(), 2);
    let binance = symbols
        .iter()
        .find(|symbol| symbol["symbol"] == "binance:BTCUSDT")
        .expect("binance");
    assert_eq!(binance["days"], 3650);
    assert_eq!(binance["reason"], "set");
    assert_eq!(binance["running"], false);
    let eur = symbols
        .iter()
        .find(|symbol| symbol["symbol"] == "EURUSD")
        .expect("eurusd");
    assert_eq!(eur["days"], 7);
    assert_eq!(eur["reason"], "set");

    // Removing a symbol stops its job but keeps the rows.
    let response = call(
        &state,
        request(
            Method::PUT,
            "/api/archive/symbols",
            Some(json!({ "symbols": ["EURUSD"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json(response).await["symbols"]
            .as_array()
            .expect("symbols")
            .len(),
        1
    );
    let rows: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_candles")
        .fetch_one(&pool)
        .await
        .expect("rows");
    assert_eq!(rows.0, 60, "a removed symbol keeps its rows");

    // Re-add it and purge: rows and ranges go, the set stays empty.
    let readded = call(
        &state,
        request(
            Method::PUT,
            "/api/archive/symbols",
            Some(json!({ "symbols": ["binance:BTCUSDT"] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(readded.status(), StatusCode::OK);
    assert_eq!(
        json(readded).await["symbols"]
            .as_array()
            .expect("symbols")
            .len(),
        1
    );
    let response = call(
        &state,
        request(
            Method::PUT,
            "/api/archive/symbols?purge=1",
            Some(json!({ "symbols": [] })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json(response).await["symbols"]
            .as_array()
            .expect("symbols")
            .len(),
        0
    );
    let rows: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_candles")
        .fetch_one(&pool)
        .await
        .expect("rows");
    assert_eq!(rows.0, 0, "purge drops the symbol's rows");
    let ranges: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_ranges")
        .fetch_one(&pool)
        .await
        .expect("ranges");
    assert_eq!(ranges.0, 0);
}

#[tokio::test]
async fn manual_backfill_queues_one_job_and_rejects_an_unknown_symbol() {
    let pool = db::open_memory().await.expect("db");
    let config = BackfillConfig {
        symbols: vec!["binance:BTCUSDT".to_owned()],
        ..BackfillConfig::default()
    };
    let state = AppState::new(pool.clone(), "secret").with_archive(config);
    let token = login(&state).await;

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/archive/backfill",
            Some(json!({ "symbol": "binance:BTCUSDT" })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    let symbol = &body["symbols"][0];
    assert_eq!(symbol["symbol"], "binance:BTCUSDT");
    assert_eq!(symbol["reason"], "manual");
    assert_eq!(symbol["running"], false);

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/archive/backfill",
            Some(json!({ "symbol": "SOLUSD" })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"]["code"], "bad_request");
}

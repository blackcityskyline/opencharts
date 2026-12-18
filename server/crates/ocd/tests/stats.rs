//! 38.4 — `/api/stats/range` against a brute-force reference.
//!
//! The seeded hour is deliberately synthetic (a sawtooth range) and spans the
//! London DST change on 2026-03-29, so a wrong hour edge, a wrong day label or
//! an ignored weekday all fail here.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use oc_core::sessions::Sessions;
use ocd::{
    app,
    archive::{Archive, Candle},
    db,
    oanda::Instrument,
    source::SourceId,
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

const FROM: &str = "2026-03-23";
const TO: &str = "2026-04-04";
const TICK: &str = "1e-5";

fn day(value: &str) -> NaiveDate {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").expect("date")
}

fn synthetic() -> Vec<Candle> {
    let start = day("2026-03-22")
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp();
    let end = day("2026-04-05")
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp();
    (start..end)
        .step_by(60)
        .enumerate()
        .map(|(index, time)| {
            // On the 1e-5 grid the archive stores, so the round trip through
            // integer ticks cannot change a value.
            let quantize = |value: f64| (value * 1e5).round() / 1e5;
            let high = quantize(1.100_00 + ((index * 7919) % 5000) as f64 / 1_000_000.0);
            let low = quantize(1.100_00 - ((index * 104_729) % 3000) as f64 / 1_000_000.0);
            Candle {
                time,
                open: low,
                high,
                low,
                close: high,
                volume: 1.0,
            }
        })
        .collect()
}

/// hour, days, min, max, mean, median, min day, max day.
type Row = (u32, usize, f64, f64, f64, f64, String, String);

/// Plain loops over every bar, every day, every hour of the session. No
/// library helper is used on purpose: this is the specification.
fn brute_force(
    bars: &[Candle],
    session: &oc_core::sessions::Session,
    weekday: Option<Weekday>,
) -> (Vec<Row>, usize) {
    let mut by_hour: BTreeMap<u32, Vec<(NaiveDate, f64)>> = BTreeMap::new();
    let mut skipped = 0;
    let mut date = day(FROM);
    while date < day(TO) {
        if weekday.is_none_or(|wanted| date.weekday() == wanted) {
            let (start, end) = session.window(date);
            let hours = (end - start + 3_599) / 3_600;
            for hour in 0..hours {
                let low_at = start + hour * 3_600;
                let high_at = (low_at + 3_600).min(end);
                let mut low = f64::INFINITY;
                let mut high = f64::NEG_INFINITY;
                for bar in bars {
                    if bar.time >= low_at && bar.time < high_at {
                        low = low.min(bar.low);
                        high = high.max(bar.high);
                    }
                }
                if low.is_finite() {
                    by_hour
                        .entry(hour as u32)
                        .or_default()
                        .push((date, high - low));
                } else {
                    skipped += 1;
                }
            }
        }
        date += Duration::days(1);
    }
    let rows = by_hour
        .into_iter()
        .map(|(hour, mut values)| {
            values.sort_by(|left, right| left.1.total_cmp(&right.1));
            let count = values.len();
            let total: f64 = values.iter().map(|(_, value)| value).sum();
            let middle = count / 2;
            let median = if count.is_multiple_of(2) {
                (values[middle - 1].1 + values[middle].1) / 2.0
            } else {
                values[middle].1
            };
            let first = values.first().expect("value").1;
            let last = values.last().expect("value").1;
            let date_of = |value: f64| {
                values
                    .iter()
                    .find(|(_, candidate)| *candidate == value)
                    .expect("extreme")
                    .0
                    .format("%Y-%m-%d")
                    .to_string()
            };
            (
                hour,
                count,
                first,
                last,
                total / count as f64,
                median,
                date_of(first),
                date_of(last),
            )
        })
        .collect();
    (rows, skipped)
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
        .expect("cookie pair")
        .strip_prefix("ocd_session=")
        .expect("cookie name")
        .to_owned()
}

async fn seeded() -> (AppState, Vec<Candle>) {
    let pool = db::open_memory().await.expect("db");
    let state = AppState::new(pool.clone(), "secret");
    state.interest().set_source_instruments(
        SourceId::Oanda,
        &[Instrument {
            market_hours: None,
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.02,
        }],
    );
    let bars = synthetic();
    Archive::new(pool)
        .write_m1("oanda", "EURUSD", TICK, &bars)
        .await
        .expect("seed");
    (state, bars)
}

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-9 * right.abs().max(1.0)
}

#[tokio::test]
async fn the_endpoint_matches_the_brute_force_reference_across_a_dst_change() {
    let (state, bars) = seeded().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::GET,
            &format!(
                "/api/stats/range?symbols=EURUSD&from={FROM}&to={TO}&weekday=wed&session=london&bucket=hour&tz=Europe/London"
            ),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = serde_json::from_slice::<Value>(
        &to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body"),
    )
    .expect("json");

    let session = Sessions::defaults().get("london").expect("london").clone();
    let (wanted, skipped) = brute_force(&bars, &session, Some(Weekday::Wed));

    let symbol = &body["symbols"][0];
    assert_eq!(symbol["symbol"], "EURUSD");
    assert_eq!(symbol["skipped"].as_u64().unwrap(), skipped as u64);
    let got = symbol["hours"].as_array().expect("hours");
    assert_eq!(got.len(), wanted.len());
    for (row, want) in got.iter().zip(wanted.iter()) {
        let (hour, days, min, max, mean, median, min_day, max_day) = want;
        assert_eq!(row["hour"], *hour as u64);
        assert_eq!(row["days"], *days as u64);
        assert!(close(row["price"]["min"].as_f64().unwrap(), *min));
        assert!(close(row["price"]["max"].as_f64().unwrap(), *max));
        assert!(close(row["price"]["mean"].as_f64().unwrap(), *mean));
        assert!(close(row["price"]["median"].as_f64().unwrap(), *median));
        // Pips are price / 0.0001 for a five-decimal quote.
        assert!(close(row["pips"]["min"].as_f64().unwrap(), min / 0.0001));
        assert_eq!(row["minDay"]["date"].as_str().unwrap(), min_day);
        assert!(close(row["minDay"]["price"].as_f64().unwrap(), *min));
        assert_eq!(row["maxDay"]["date"].as_str().unwrap(), max_day);
        assert!(close(row["maxDay"]["price"].as_f64().unwrap(), *max));
    }
    assert_eq!(symbol["pip"], 0.0001);
}

#[tokio::test]
async fn missing_data_is_excluded_and_counted() {
    let (_state, mut bars) = seeded().await;
    // Drop one London hour on Wednesday 2026-03-25 (GMT, hour 2 = 10:00–11:00Z).
    let hole = day("2026-03-25")
        .and_hms_opt(10, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp();
    bars.retain(|bar| bar.time < hole || bar.time >= hole + 3_600);
    let pool = db::open_memory().await.expect("db");
    let fresh = AppState::new(pool.clone(), "secret");
    fresh.interest().set_source_instruments(
        SourceId::Oanda,
        &[Instrument {
            market_hours: None,
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.02,
        }],
    );
    Archive::new(pool)
        .write_m1("oanda", "EURUSD", TICK, &bars)
        .await
        .expect("seed");

    let token = login(&fresh).await;
    let response = call(
        &fresh,
        request(
            Method::GET,
            &format!(
                "/api/stats/range?symbols=EURUSD&from={FROM}&to={TO}&weekday=wed&session=london&tz=Europe/London"
            ),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = serde_json::from_slice::<Value>(
        &to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("body"),
    )
    .expect("json");
    let session = Sessions::defaults().get("london").unwrap().clone();
    let (wanted, skipped) = brute_force(&bars, &session, Some(Weekday::Wed));
    assert_eq!(
        body["symbols"][0]["skipped"].as_u64().unwrap(),
        skipped as u64
    );
    assert_eq!(skipped, 1, "exactly the seeded hole");
    // Hour 2 lost one of its two Wednesdays.
    let hour_two = body["symbols"][0]["hours"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["hour"] == 2)
        .expect("hour 2");
    assert_eq!(hour_two["days"], 1);
    assert_eq!(
        wanted.len(),
        body["symbols"][0]["hours"].as_array().unwrap().len()
    );
}

#[tokio::test]
async fn bad_input_is_a_400() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;
    let base = format!(
        "/api/stats/range?symbols=EURUSD&from={FROM}&to={TO}&session={{session}}&tz=Europe/London"
    );
    let cases = [
        ("unknown session", base.replace("{session}", "atlantis")),
        (
            "unknown symbol",
            base.replace("{session}", "london")
                .replace("EURUSD", "NOPE"),
        ),
        (
            "unknown bucket",
            format!("{}&bucket=day", base.replace("{session}", "london")),
        ),
        (
            "unknown weekday",
            base.replace("{session}", "london")
                .replace("tz=", "weekday=funday&tz="),
        ),
        (
            "unknown zone",
            base.replace("{session}", "london")
                .replace("Europe/London", "Mars/Olympus"),
        ),
    ];
    for (name, uri) in cases {
        let response = call(&state, request(Method::GET, &uri, None, Some(&token))).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name}: {uri}");
    }
}

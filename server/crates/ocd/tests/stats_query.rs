//! 48.2 — `POST /api/stats/query` against a brute-force reference.
//!
//! The reference below is a plain loop over the seeded bars: it re-implements
//! the metric, the grouping and the four aggregates on purpose, so an error in
//! the engine cannot hide behind a shared helper. The seed spans the London DST
//! change on 2026-03-29 and the fall-back on 2026-10-25.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc, Weekday};
use oc_core::sessions::{Session, Sessions};
use oc_core::stats::Tz;
use ocd::{
    app,
    archive::{Archive, Candle},
    calendar::{upsert, CalendarEvent},
    db,
    oanda::Instrument,
    source::SourceId,
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

const FROM: &str = "2026-03-23";
const TO: &str = "2026-03-27";
const TICK: &str = "1e-5";
const SYMBOL: &str = "EURUSD";
const TZ: &str = "Europe/London";
const WEEKDAYS: [&str; 2] = ["mon", "wed"];

fn day(value: &str) -> NaiveDate {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").expect("date")
}

fn midnight(value: &str) -> i64 {
    day(value)
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc()
        .timestamp()
}

fn zone() -> Tz {
    TZ.parse().expect("zone")
}

/// Deterministic M1 bars: a sawtooth range and an open/close that differ, so
/// every metric has its own value. Volume is one per bar, which makes a doubled
/// clock hour visible as 120 instead of 60.
fn synthetic() -> Vec<Candle> {
    let quantize = |value: f64| (value * 1e5).round() / 1e5;
    let mut bars = Vec::new();
    let windows = [
        (midnight("2026-03-22"), midnight("2026-03-30")),
        (midnight("2026-10-24"), midnight("2026-10-27")),
    ];
    for (start, end) in windows {
        let mut index = 0_u64;
        let mut time = start;
        while time < end {
            index += 1;
            let open = quantize(1.100_00 + ((index * 13) % 97) as f64 / 1e5);
            let close = quantize(1.100_00 + ((index * 29) % 101) as f64 / 1e5);
            let high = quantize(open.max(close) + ((index * 7) % 23) as f64 / 1e5);
            let low = quantize(open.min(close) - ((index * 11) % 19) as f64 / 1e5);
            bars.push(Candle {
                time,
                open,
                high,
                low,
                close,
                volume: 1.0,
            });
            time += 60;
        }
    }
    bars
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
    let bytes = to_bytes(response.into_body(), 1024 * 1024 * 8)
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

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-9 * right.abs().max(1.0)
}

#[derive(Default, Clone)]
struct RefFilters {
    weekdays: Vec<Weekday>,
    session: Option<Session>,
    hours: Option<(u32, u32)>,
    exclude_days: Vec<NaiveDate>,
}

#[derive(Default, Clone, Copy)]
struct Fold {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
    true_range: f64,
}

/// Values per group, one per (date, symbol) bucket — the specification.
fn reference(
    bars: &[Candle],
    metric: &str,
    group_by: &str,
    filters: &RefFilters,
    tz: Tz,
) -> BTreeMap<String, Vec<f64>> {
    let mut buckets: BTreeMap<(String, NaiveDate), Fold> = BTreeMap::new();
    let mut previous_close: Option<f64> = None;
    for bar in bars {
        let true_range = match previous_close {
            Some(previous) => (bar.high - bar.low)
                .max((bar.high - previous).abs())
                .max((bar.low - previous).abs()),
            None => bar.high - bar.low,
        };
        previous_close = Some(bar.close);

        let local = DateTime::<Utc>::from_timestamp(bar.time, 0)
            .expect("timestamp")
            .with_timezone(&tz);
        let date = local.date_naive();
        if date < day(FROM) || date >= day(TO) {
            continue;
        }
        if filters.exclude_days.contains(&date) {
            continue;
        }
        if !filters.weekdays.is_empty() && !filters.weekdays.contains(&date.weekday()) {
            continue;
        }
        let clock = local.hour();
        let session_hour = filters
            .session
            .as_ref()
            .and_then(|session| session.hour_of(bar.time));
        if filters.session.is_some() && session_hour.is_none() {
            continue;
        }
        if let Some((from, to)) = filters.hours {
            let hour = if filters.session.is_some() {
                session_hour
            } else {
                Some(clock)
            };
            if !hour.is_some_and(|hour| hour >= from && hour < to) {
                continue;
            }
        }
        let key = match group_by {
            "session_hour" => format!(
                "{}:{}",
                filters.session.as_ref().expect("session").id,
                session_hour.expect("session hour")
            ),
            "clock_hour" => clock.to_string(),
            "weekday" => ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
                [date.weekday().num_days_from_monday() as usize]
                .to_owned(),
            "month" => date.format("%Y-%m").to_string(),
            "day" => date.format("%Y-%m-%d").to_string(),
            "symbol" => SYMBOL.to_owned(),
            other => panic!("unknown group_by {other}"),
        };
        buckets
            .entry((key, date))
            .and_modify(|fold| {
                fold.high = fold.high.max(bar.high);
                fold.low = fold.low.min(bar.low);
                fold.close = bar.close;
                fold.volume += bar.volume;
                fold.true_range = fold.true_range.max(true_range);
            })
            .or_insert(Fold {
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
                true_range,
            });
    }

    let mut values: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for ((key, _date), fold) in buckets {
        let value = match metric {
            "range" => fold.high - fold.low,
            "true_range" => fold.true_range,
            "open_to_close" => fold.close - fold.open,
            "high_from_open" => fold.high - fold.open,
            "low_from_open" => fold.open - fold.low,
            "abs_return" => (fold.close - fold.open).abs(),
            "volume" => fold.volume,
            other => panic!("unknown metric {other}"),
        };
        values.entry(key).or_default().push(value);
    }
    values
}

fn four(values: &[f64]) -> (usize, f64, f64, f64) {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let total: f64 = sorted.iter().sum();
    (
        sorted.len(),
        sorted[0],
        sorted[sorted.len() - 1],
        total / sorted.len() as f64,
    )
}

fn body(metric: &str, group_by: &str, filters: Value) -> Value {
    json!({
        "symbols": [SYMBOL],
        "from": FROM,
        "to": TO,
        "timezone": TZ,
        "filters": filters,
        "metric": metric,
        "unit": "price",
        "group_by": group_by,
        "aggregates": ["count", "min", "max", "mean"],
    })
}

#[tokio::test]
async fn every_metric_and_every_group_matches_the_brute_force_loop() {
    let (state, bars) = seeded().await;
    let token = login(&state).await;
    let session = Sessions::defaults().get("london").expect("london").clone();
    let filters = RefFilters {
        weekdays: vec![Weekday::Mon, Weekday::Wed],
        session: Some(session),
        hours: None,
        exclude_days: Vec::new(),
    };
    let sent = json!({
        "session": "london",
        "weekdays": WEEKDAYS,
    });

    for metric in [
        "range",
        "true_range",
        "open_to_close",
        "high_from_open",
        "low_from_open",
        "abs_return",
        "volume",
    ] {
        for group_by in [
            "session_hour",
            "clock_hour",
            "weekday",
            "month",
            "day",
            "symbol",
        ] {
            let response = call(
                &state,
                request(
                    Method::POST,
                    "/api/stats/query",
                    Some(body(metric, group_by, sent.clone())),
                    Some(&token),
                ),
            )
            .await;
            let status = response.status();
            let report = json(response).await;
            assert_eq!(status, StatusCode::OK, "{metric}/{group_by}: {report}");
            let wanted = reference(&bars, metric, group_by, &filters, zone());
            let got = report["groups"].as_array().expect("groups");
            assert_eq!(
                got.len(),
                wanted.len(),
                "{metric}/{group_by} group count: {report}"
            );
            assert_eq!(report["truncated"], false);
            for row in got {
                let key = row["key"].as_str().expect("key");
                let values = wanted
                    .get(key)
                    .unwrap_or_else(|| panic!("{metric}/{group_by}: unexpected group {key}"));
                let (count, min, max, mean) = four(values);
                let aggregates = &row["aggregates"];
                assert_eq!(row["buckets"], count as u64, "{metric}/{group_by}/{key}");
                assert!(
                    close(aggregates["count"].as_f64().unwrap(), count as f64),
                    "{metric}/{group_by}/{key}: count {:?} != {count}",
                    aggregates["count"]
                );
                assert!(
                    close(aggregates["min"].as_f64().unwrap(), min),
                    "{metric}/{group_by}/{key}: min {:?} != {min}",
                    aggregates["min"]
                );
                assert!(
                    close(aggregates["max"].as_f64().unwrap(), max),
                    "{metric}/{group_by}/{key}: max {:?} != {max}",
                    aggregates["max"]
                );
                assert!(
                    close(aggregates["mean"].as_f64().unwrap(), mean),
                    "{metric}/{group_by}/{key}: mean {:?} != {mean}",
                    aggregates["mean"]
                );
            }
        }
    }
}

#[tokio::test]
async fn the_hours_filter_keeps_the_session_hours_it_names() {
    let (state, bars) = seeded().await;
    let token = login(&state).await;
    let session = Sessions::defaults().get("london").expect("london").clone();
    let filters = RefFilters {
        weekdays: vec![Weekday::Mon, Weekday::Wed],
        session: Some(session),
        hours: Some((2, 4)),
        exclude_days: Vec::new(),
    };
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(body(
                "range",
                "session_hour",
                json!({"session": "london", "weekdays": WEEKDAYS, "hours": {"from": 2, "to": 4}}),
            )),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let report = json(response).await;
    let keys: Vec<&str> = report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["london:2", "london:3"]);

    let wanted = reference(&bars, "range", "session_hour", &filters, zone());
    for row in report["groups"].as_array().unwrap() {
        let values = &wanted[row["key"].as_str().unwrap()];
        let (count, _, _, mean) = four(values);
        assert_eq!(row["buckets"], count as u64);
        assert!(close(row["aggregates"]["mean"].as_f64().unwrap(), mean));
    }
}

#[tokio::test]
async fn a_range_with_a_dst_change_has_23_spring_hours_and_a_double_autumn_hour() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;
    let call_body = |from: &str, to: &str, metric: &str, aggregates: Value| {
        json!({
            "symbols": [SYMBOL],
            "from": from,
            "to": to,
            "timezone": TZ,
            "metric": metric,
            "unit": "price",
            "group_by": "clock_hour",
            "aggregates": aggregates,
        })
    };

    // Spring forward: 01:00 local never happens.
    let spring = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(call_body(
                "2026-03-29",
                "2026-03-30",
                "range",
                json!(["count"]),
            )),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(spring.status(), StatusCode::OK);
    let spring = json(spring).await;
    let keys: Vec<&str> = spring["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 23, "spring day has 23 clock hours");
    assert!(!keys.contains(&"1"));
    assert!(keys.contains(&"0") && keys.contains(&"2"));

    // Fall back: 01:00 local happens twice and folds into one 120-bar bucket.
    let autumn = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(call_body(
                "2026-10-25",
                "2026-10-26",
                "volume",
                json!(["mean"]),
            )),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(autumn.status(), StatusCode::OK);
    let autumn = json(autumn).await;
    let groups = autumn["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 24, "fall-back day has 24 clock hours");
    let hour_one = groups.iter().find(|row| row["key"] == "1").expect("hour 1");
    assert_eq!(hour_one["buckets"], 1);
    assert!(close(
        hour_one["aggregates"]["mean"].as_f64().unwrap(),
        120.0
    ));
    let hour_two = groups.iter().find(|row| row["key"] == "2").expect("hour 2");
    assert!(close(
        hour_two["aggregates"]["mean"].as_f64().unwrap(),
        60.0
    ));
}

#[tokio::test]
async fn calendar_days_are_excluded_when_the_calendar_names_them() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;
    let event = CalendarEvent {
        id: "us-cpi".to_owned(),
        ts: midnight("2026-03-25") + 14 * 3_600 + 30 * 60,
        ts_kind: "time".to_owned(),
        currency: "USD".to_owned(),
        title: "CPI m/m".to_owned(),
        impact: "high".to_owned(),
        forecast: "0.3%".to_owned(),
        previous: "0.2%".to_owned(),
        actual: String::new(),
        source: "test".to_owned(),
    };
    upsert(&state.pool, &[event]).await.expect("calendar seed");

    // The date comes from the calendar endpoint, not from the test's guess.
    let calendar = call(
        &state,
        request(
            Method::GET,
            &format!(
                "/api/calendar?from={}&to={}&currencies=USD&impact=high",
                midnight("2026-03-23"),
                midnight("2026-03-31")
            ),
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(calendar.status(), StatusCode::OK);
    let calendar = json(calendar).await;
    let events = calendar["events"].as_array().expect("events");
    assert_eq!(events.len(), 1);
    let ts = events[0]["ts"].as_i64().expect("ts");
    let date = DateTime::<Utc>::from_timestamp(ts, 0)
        .expect("timestamp")
        .with_timezone(&zone())
        .date_naive();
    assert_eq!(date, day("2026-03-25"));

    let without = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(body("range", "day", json!({"session": "london"}))),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(without.status(), StatusCode::OK);
    let without = json(without).await;
    assert!(without["groups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["key"] == date.format("%Y-%m-%d").to_string()));

    let with = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(body(
                "range",
                "day",
                json!({"session": "london", "exclude_days": [date.format("%Y-%m-%d").to_string()]}),
            )),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(with.status(), StatusCode::OK);
    let with = json(with).await;
    let groups = with["groups"].as_array().unwrap();
    assert_eq!(
        groups.len(),
        without["groups"].as_array().unwrap().len() - 1
    );
    assert!(!groups
        .iter()
        .any(|row| row["key"] == date.format("%Y-%m-%d").to_string()));
}

#[tokio::test]
async fn the_owners_example_runs_from_one_request() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": [SYMBOL],
                "from": "2025-12-01",
                "to": "2026-12-01",
                "timezone": TZ,
                "filters": {"session": "london", "weekdays": ["wed"]},
                "metric": "range",
                "unit": "pips",
                "group_by": "session_hour",
                "aggregates": [
                    "count", "min", "max", "mean", "median",
                    "p10", "p25", "p75", "p90", "stddev"
                ],
                "with_days": true
            })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let report = json(response).await;
    let groups = report["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 9, "the London session has nine elapsed hours");
    for row in groups {
        assert!(row["minDay"]["date"].is_string());
        assert!(row["maxDay"]["date"].is_string());
        // Pips: 2.0 price on a five-decimal quote is 20 000 pips.
        assert!(row["aggregates"]["max"].as_f64().unwrap() > 1.0);
    }
    assert_eq!(report["cells"], 108, "nine rows × twelve columns");
    assert_eq!(report["truncated"], false);
}

#[tokio::test]
async fn an_unknown_field_or_metric_is_a_400_naming_the_field() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;

    let unknown_field = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": [SYMBOL], "from": FROM, "to": TO,
                "metric": "range", "group_by": "day", "bogus": 1
            })),
            Some(&token),
        ),
    )
    .await;
    assert_eq!(unknown_field.status(), StatusCode::BAD_REQUEST);
    let message = json(unknown_field).await["error"]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        message.contains("bogus"),
        "message names the field: {message}"
    );

    for (key, value) in [("metric", "nope"), ("group_by", "nope"), ("unit", "nope")] {
        let mut payload = body("range", "day", json!({}));
        payload[key] = json!(value);
        let response = call(
            &state,
            request(
                Method::POST,
                "/api/stats/query",
                Some(payload),
                Some(&token),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{key}");
        let message = json(response).await["error"]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(message.contains(key), "message names {key}: {message}");
    }
}

#[tokio::test]
async fn too_many_cells_are_truncated_not_served_whole() {
    // One bar per day, one thousand days: enough groups to hit the cap without
    // seeding a million minutes.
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
    let start = midnight("2023-01-01");
    let bars: Vec<Candle> = (0..1_000_i64)
        .map(|index| Candle {
            time: start + index * 86_400 + 12 * 3_600,
            open: 1.1,
            high: 1.100_5,
            low: 1.099_5,
            close: 1.1,
            volume: 1.0,
        })
        .collect();
    Archive::new(pool)
        .write_m1("oanda", "EURUSD", TICK, &bars)
        .await
        .expect("seed");
    let token = login(&state).await;

    let response = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": [SYMBOL],
                "from": "2023-01-01",
                "to": "2026-01-01",
                "timezone": TZ,
                "filters": {"session": "london"},
                "metric": "range",
                "unit": "price",
                "group_by": "day",
                "aggregates": [
                    "count", "min", "max", "mean", "median",
                    "p10", "p25", "p75", "p90", "stddev"
                ],
                "with_days": true
            })),
            Some(&token),
        ),
    )
    .await;
    let status = response.status();
    let report = json(response).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["truncated"], true);
    assert_eq!(report["cells"], 9_996, "833 rows × twelve columns");
    assert_eq!(report["groups"].as_array().unwrap().len(), 833);
}

/// 70.8 reviewer: an open-ended date range must be refused up front, not walked
/// one local day per SQL query (and once more in skipped_hours).
#[tokio::test]
async fn a_range_wider_than_ten_years_is_refused_before_reading() {
    let (state, _bars) = seeded().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": [SYMBOL],
                "from": "2000-01-01",
                "to": "2100-01-01",
                "metric": "range",
                "group_by": "day"
            })),
            Some(&token),
        ),
    )
    .await;
    let status = response.status();
    let report = json(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{report}");
    let message = report["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("10 years"), "{message}");

    let response = call(
        &state,
        request(
            Method::GET,
            "/api/stats/range?symbols=EURUSD&from=2000-01-01&to=2100-01-01&session=london&tz=Europe/London",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let report = json(response).await;
    let message = report["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("10 years"), "{message}");
}

/// 70.29 (1): true range of the first bar of a window is measured against the
/// close of the last archive bar before the window, not high minus low.
#[tokio::test]
async fn the_first_bar_of_a_window_uses_the_previous_close() {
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
    let bars = vec![
        Candle {
            time: midnight("2026-03-23") - 60,
            open: 1.1,
            high: 1.100_2,
            low: 1.099_8,
            close: 1.1,
            volume: 1.0,
        },
        Candle {
            time: midnight("2026-03-23"),
            open: 1.2,
            high: 1.200_2,
            low: 1.199_8,
            close: 1.200_1,
            volume: 1.0,
        },
    ];
    Archive::new(pool)
        .write_m1("oanda", "EURUSD", TICK, &bars)
        .await
        .expect("seed");
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": [SYMBOL],
                "from": "2026-03-23",
                "to": "2026-03-24",
                "timezone": "UTC",
                "metric": "true_range",
                "unit": "price",
                "group_by": "day",
                "aggregates": ["max", "count"],
            })),
            Some(&token),
        ),
    )
    .await;
    let status = response.status();
    let report = json(response).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    let groups = report["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "{report}");
    assert_eq!(groups[0]["buckets"], 1);
    let max = groups[0]["aggregates"]["max"].as_f64().expect("max");
    assert!(close(max, 0.100_2), "previous close gap, got {max}");
}

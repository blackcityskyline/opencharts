//! 65.7a / 65.7 — history dataset kinds, the single/composite reader, the
//! seam offset and duplicate-batch freshness.

mod support;

use std::{fs, path::PathBuf};

use axum::http::{Method, StatusCode};
use ocd::{
    history::{Bar, DatasetKind, HistoryStore, NewBatch},
    AppState,
};
use serde_json::Value;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ocd-history-read-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar {
        ts,
        o: close - 0.1,
        h: close + 0.2,
        l: close - 0.3,
        c: close,
        v: 10.0,
        n_ticks: 5,
    }
}

fn batch<'a>(source: &'a str, batch_id: &'a str, imported_at: i64) -> NewBatch<'a> {
    NewBatch {
        source,
        venue: "test",
        symbol_in_source: "TEST",
        price_side: "mid",
        tf: "1m",
        batch_id,
        imported_at,
    }
}

async fn authed_state(root: &PathBuf) -> (AppState, String) {
    let state =
        AppState::new(ocd::db::open_memory().await.expect("db"), "secret").with_history_dir(root);
    let response = support::login_response(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    (state, support::session_cookie(&response))
}

fn series_of<'a>(body: &'a Value, symbol: &str) -> &'a Value {
    body.as_array()
        .and_then(|rows| rows.iter().find(|row| row["symbol"] == symbol))
        .unwrap_or_else(|| panic!("{symbol} missing from {body}"))
}

#[tokio::test]
async fn history_symbols_mark_backtest_only_kind_and_composite_is_400() {
    let root = temp("kind");
    let ts = 1_704_067_200;
    HistoryStore::new(&root)
        .write_batch_with_kind(
            "NQ",
            2024,
            &batch("databento", "b1", 1),
            &[bar(ts + 60, 15_000.0)],
            DatasetKind::BacktestOnly,
        )
        .await
        .expect("backtest-only batch");
    let (state, session) = authed_state(&root).await;

    let symbols = support::call(
        &state,
        support::session_request(Method::GET, "/api/history/symbols", None, &session),
    )
    .await;
    assert_eq!(symbols.status(), StatusCode::OK);
    let symbols = support::body(symbols).await;
    assert_eq!(series_of(&symbols, "NQ")["kind"], "backtest_only");

    let response = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=NQ&tf=1m&from={}&to={}&mode=composite",
                ts,
                ts + 3600
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = support::body(response).await;
    assert_eq!(body["error"]["code"], "backtest_only");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("backtest_only") || text.contains("composite")),
        "{body}"
    );

    let single = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=NQ&tf=1m&from={}&to={}&mode=single",
                ts,
                ts + 3600
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(single.status(), StatusCode::OK);
    let body = support::body(single).await;
    assert_eq!(body["kind"], "backtest_only");
    assert_eq!(body["bars"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn history_symbols_mark_live_extendable_by_default() {
    let root = temp("live-kind");
    let ts = 1_704_067_200;
    HistoryStore::new(&root)
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "b1", 1),
            &[bar(ts + 60, 1.10)],
        )
        .await
        .expect("live batch");
    let (state, session) = authed_state(&root).await;
    let symbols = support::call(
        &state,
        support::session_request(Method::GET, "/api/history/symbols", None, &session),
    )
    .await;
    assert_eq!(symbols.status(), StatusCode::OK);
    let symbols = support::body(symbols).await;
    assert_eq!(series_of(&symbols, "EURUSD")["kind"], "live_extendable");
}

#[tokio::test]
async fn single_read_uses_the_latest_batch_per_minute_without_double_counting() {
    let root = temp("duplicate");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "older-batch", 1),
            &[bar(ts + 60, 1.10)],
        )
        .await
        .expect("older batch");
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "newer-batch", 2),
            &[bar(ts + 60, 1.20)],
        )
        .await
        .expect("newer batch");
    let (state, session) = authed_state(&root).await;
    let response = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=EURUSD&tf=1m&from={}&to={}&mode=single",
                ts,
                ts + 3600
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = support::body(response).await;
    let bars = body["bars"].as_array().expect("bars");
    assert_eq!(
        bars.len(),
        1,
        "the source's minute must not be counted twice"
    );
    assert!((bars[0]["close"].as_f64().expect("close") - 1.20).abs() < 1e-12);
    assert_eq!(body["sources"], serde_json::json!(["dukascopy"]));
    assert_eq!(body["datasetHash"].as_str().map(str::len), Some(64));
}

#[tokio::test]
async fn composite_read_measures_the_injected_offset_and_never_rewrites_storage() {
    let root = temp("composite");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200; // 2024-01-01T00:00:00Z
    let seam = ts + 2 * 86_400;
    let start = seam - 86_400;
    let end = seam + 2 * 86_400;
    let offset = 0.0005;
    let live_close =
        |time: i64| 1.10 + ((time.div_euclid(3600).rem_euclid(7) as f64) - 3.0) * 0.0001;
    let history_bars: Vec<Bar> = (start..end)
        .step_by(3600)
        .map(|time| {
            let close = live_close(time) + offset;
            Bar {
                ts: time,
                o: close - 0.0001,
                h: close + 0.0002,
                l: close - 0.0002,
                c: close,
                v: 1.0,
                n_ticks: 1,
            }
        })
        .collect();
    store
        .write_batch(
            "EURUSD",
            2024,
            &batch("dukascopy", "history", 1),
            &history_bars,
        )
        .await
        .expect("history batch");
    let history_file = store.file_path("EURUSD", 2024);
    let file_before = fs::read(&history_file).expect("history file");

    let state =
        AppState::new(ocd::db::open_memory().await.expect("db"), "secret").with_history_dir(&root);
    let archive = ocd::archive::Archive::new(state.pool.clone());
    let live_candles: Vec<ocd::archive::Candle> = (seam..end)
        .step_by(3600)
        .map(|time| ocd::archive::Candle {
            time,
            open: live_close(time) - 0.0001,
            high: live_close(time) + 0.0002,
            low: live_close(time) - 0.0002,
            close: live_close(time),
            volume: 1.0,
        })
        .collect();
    archive
        .write_m1("oanda", "EURUSD", "0.00001", &live_candles)
        .await
        .expect("live bars");
    archive
        .mark_range("oanda", "EURUSD", seam, end)
        .await
        .expect("complete live range");
    let response = support::login_response(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let session = support::session_cookie(&response);

    let url = format!(
        "/api/history/read?symbol=EURUSD&tf=1m&from={}&to={}&mode=composite",
        start, end
    );
    let plain = support::call(
        &state,
        support::session_request(Method::GET, &url, None, &session),
    )
    .await;
    assert_eq!(plain.status(), StatusCode::OK);
    let body = support::body(plain).await;
    let seam_info = &body["seam"];
    assert_eq!(seam_info["time"], seam);
    assert!((seam_info["medianOffset"].as_f64().expect("median") - offset).abs() < 1e-9);
    assert!((seam_info["p95Offset"].as_f64().expect("p95") - offset).abs() < 1e-9);
    assert_eq!(seam_info["adjusted"], false);
    let bars = body["bars"].as_array().expect("bars");
    let old = bars
        .iter()
        .find(|bar| bar["time"] == start)
        .expect("old bar");
    assert!((old["close"].as_f64().expect("close") - (live_close(start) + offset)).abs() < 1e-9);
    let seam_bar = bars
        .iter()
        .find(|bar| bar["time"] == seam)
        .expect("seam bar");
    assert!((seam_bar["close"].as_f64().expect("close") - live_close(seam)).abs() < 1e-9);

    let adjusted = support::call(
        &state,
        support::session_request(Method::GET, &format!("{url}&adjust=true"), None, &session),
    )
    .await;
    assert_eq!(adjusted.status(), StatusCode::OK);
    let body = support::body(adjusted).await;
    assert_eq!(body["seam"]["adjusted"], true);
    let bars = body["bars"].as_array().expect("bars");
    let old = bars
        .iter()
        .find(|bar| bar["time"] == start)
        .expect("old bar");
    assert!((old["close"].as_f64().expect("close") - live_close(start)).abs() < 1e-9);
    assert_eq!(
        fs::read(&history_file).expect("history file"),
        file_before,
        "an adjusted read must not write the offset into storage"
    );
}

#[tokio::test]
async fn composite_refuses_a_series_marked_backtest_only_even_from_a_live_source() {
    let root = temp("mixed-kind");
    let ts = 1_704_067_200;
    let store = HistoryStore::new(&root);
    store
        .write_batch_with_kind(
            "NQ",
            2024,
            &batch("databento", "b1", 1),
            &[bar(ts + 60, 15_000.0)],
            DatasetKind::BacktestOnly,
        )
        .await
        .expect("backtest-only source");
    store
        .write_batch(
            "NQ",
            2024,
            &batch("dukascopy", "live", 2),
            &[bar(ts + 120, 15_001.0)],
        )
        .await
        .expect("live source");
    let (state, session) = authed_state(&root).await;
    let response = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=NQ&tf=1m&from={}&to={}&mode=composite&source=dukascopy",
                ts,
                ts + 3600
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = support::body(response).await;
    assert_eq!(body["error"]["code"], "backtest_only", "{body}");
}

#[tokio::test]
async fn composite_serves_an_old_range_and_rejects_an_incomplete_live_archive() {
    let root = temp("old-composite");
    let store = HistoryStore::new(&root);
    let ts = 1_704_067_200;
    let seam = ts + 2 * 86_400;
    let end = seam + 2 * 86_400;
    let offset = 0.0005;
    let live_close =
        |time: i64| 1.10 + ((time.div_euclid(3600).rem_euclid(7) as f64) - 3.0) * 0.0001;
    let history: Vec<Bar> = (ts..end)
        .step_by(3600)
        .map(|time| {
            let close = live_close(time) + offset;
            Bar {
                ts: time,
                o: close - 0.0001,
                h: close + 0.0002,
                l: close - 0.0002,
                c: close,
                v: 1.0,
                n_ticks: 1,
            }
        })
        .collect();
    store
        .write_batch("EURUSD", 2024, &batch("dukascopy", "history", 1), &history)
        .await
        .expect("history");
    let state =
        AppState::new(ocd::db::open_memory().await.expect("db"), "secret").with_history_dir(&root);
    let archive = ocd::archive::Archive::new(state.pool.clone());
    let live: Vec<ocd::archive::Candle> = (seam..end)
        .step_by(3600)
        .map(|time| ocd::archive::Candle {
            time,
            open: live_close(time) - 0.0001,
            high: live_close(time) + 0.0002,
            low: live_close(time) - 0.0002,
            close: live_close(time),
            volume: 1.0,
        })
        .collect();
    archive
        .write_m1("oanda", "EURUSD", "0.00001", &live)
        .await
        .expect("live bars");
    archive
        .mark_range("oanda", "EURUSD", seam, end)
        .await
        .expect("complete live range");
    let live_close_gbp =
        |time: i64| 1.27 + ((time.div_euclid(3600).rem_euclid(5) as f64) - 2.0) * 0.0001;
    let gbp: Vec<Bar> = (seam - 86_400..end)
        .step_by(3600)
        .map(|time| {
            let close = live_close_gbp(time);
            Bar {
                ts: time,
                o: close,
                h: close + 0.0001,
                l: close - 0.0001,
                c: close,
                v: 1.0,
                n_ticks: 1,
            }
        })
        .collect();
    store
        .write_batch("GBPUSD", 2024, &batch("dukascopy", "gbp", 1), &gbp)
        .await
        .expect("gbp history");
    let gbp_live: Vec<ocd::archive::Candle> = (seam - 86_400..end)
        .step_by(3600)
        .map(|time| ocd::archive::Candle {
            time,
            open: live_close_gbp(time),
            high: live_close_gbp(time) + 0.0001,
            low: live_close_gbp(time) - 0.0001,
            close: live_close_gbp(time),
            volume: 1.0,
        })
        .collect();
    archive
        .write_m1("oanda", "GBPUSD", "0.00001", &gbp_live)
        .await
        .expect("gbp live bars without complete range");
    let response = support::login_response(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let session = support::session_cookie(&response);

    let old_end = seam - 86_400;
    let old = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=EURUSD&tf=1m&from={}&to={}&mode=composite&adjust=true",
                ts, old_end
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(old.status(), StatusCode::OK);
    let body = support::body(old).await;
    assert_eq!(body["seam"]["time"], seam);
    assert!((body["seam"]["medianOffset"].as_f64().expect("median") - offset).abs() < 1e-9);
    assert_eq!(body["seam"]["adjusted"], true);
    let bars = body["bars"].as_array().expect("bars");
    let first = bars.first().expect("old bar");
    assert_eq!(first["time"], ts);
    assert!((first["close"].as_f64().expect("close") - live_close(ts)).abs() < 1e-9);

    let incomplete = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/read?symbol=GBPUSD&tf=1m&from={}&to={}&mode=composite",
                seam - 86_400,
                end
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(incomplete.status(), StatusCode::BAD_REQUEST);
    let body = support::body(incomplete).await;
    assert_eq!(body["error"]["code"], "live_incomplete", "{body}");
}

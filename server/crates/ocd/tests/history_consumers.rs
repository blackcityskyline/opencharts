//! 65.11 — the backtest runner and statistics consume M1 through
//! `history_read`, and the experiment record keeps the dataset hash and source
//! names of what it read.

mod support;

use std::{fs, path::PathBuf};

use axum::http::{Method, StatusCode};
use ocd::{
    history::{Bar, HistoryStore, NewBatch},
    oanda::Instrument,
    source::SourceId,
    AppState,
};
use serde_json::{json, Value};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocd-history-consumers-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar {
        ts,
        o: close - 0.0001,
        h: close + 0.0002,
        l: close - 0.0002,
        c: close,
        v: 1.0,
        n_ticks: 3,
    }
}

fn batch<'a>(source: &'a str, batch_id: &'a str, imported_at: i64) -> NewBatch<'a> {
    NewBatch {
        source,
        venue: "test",
        symbol_in_source: "EURUSD",
        price_side: "mid",
        tf: "1m",
        batch_id,
        imported_at,
    }
}

const STRATEGY: &str = r#"strategy({ id: "t", name: "t", onStep(c) { if (!c.state.done) { c.state.done = true; c.order({ side: "long", type: "market", size: 0.1 }); } } });"#;

fn backtest_body(from: i64, to: i64, source: &str) -> Value {
    json!({
        "source": STRATEGY,
        "config": {
            "symbol": "EURUSD",
            "stepSeconds": 60,
            "anchor": "calendar_day",
            "history": {
                "symbol": "EURUSD",
                "tf": "1m",
                "from": from,
                "to": to,
                "mode": "single",
                "source": source
            },
            "spec": {
                "tickSize": 0.0001, "tickValue": 10, "lotStep": 0.01,
                "minLot": 0.01, "maxLot": 100, "contractSize": 100000,
                "base": "EUR", "quote": "USD", "accountCurrency": "USD"
            },
            "account": {
                "status": "active", "equity": 10000, "balance": 10000,
                "marginUsed": 0, "positions": [], "orders": [], "dayResult": 0
            },
            "seed": 1
        }
    })
}

async fn run_backtest(state: &AppState, session: &str, from: i64, to: i64, source: &str) -> Value {
    let response = support::call(
        state,
        support::session_request(
            Method::POST,
            "/api/backtest/jobs",
            Some(backtest_body(from, to, source)),
            session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "submit history backtest");
    let accepted = support::body(response).await;
    let job = accepted["id"].as_str().expect("job id").to_owned();
    state.backtest().run_pending();
    let response = support::call(
        state,
        support::session_request(
            Method::GET,
            &format!("/api/backtest/jobs/{job}"),
            None,
            session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let job = support::body(response).await;
    assert_eq!(job["state"], "done", "backtest failed: {job}");
    let run = job["run"].as_str().expect("recorded run id").to_owned();
    let response = support::call(
        state,
        support::session_request(
            Method::GET,
            &format!("/api/backtest/runs/{run}"),
            None,
            session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    support::body(response).await
}

#[tokio::test]
async fn backtest_reads_history_and_records_dataset_hash_and_sources() {
    let root = temp("backtest");
    let history = root.join("history");
    let lab = root.join("lab");
    let store = HistoryStore::new(&history);
    let ts = 1_704_067_200;
    let bars: Vec<Bar> = (0..20)
        .map(|index| bar(ts + index * 60, 1.10 + index as f64 * 0.0001))
        .collect();
    store
        .write_batch("EURUSD", 2024, &batch("dukascopy", "duk", 1), &bars)
        .await
        .expect("dukascopy history");
    // The same fixture from a second source has the same bars, so only the
    // source identity changes the dataset hash.
    store
        .write_batch("EURUSD", 2024, &batch("ctrader", "ct", 2), &bars)
        .await
        .expect("ctrader history");

    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&history)
        .with_lab_dir(&lab);
    let response = support::login_response(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let session = support::session_cookie(&response);

    let first = run_backtest(&state, &session, ts, ts + 20 * 60, "dukascopy").await;
    assert_eq!(first["dataRange"]["steps"], 20);
    assert_eq!(first["sources"], json!(["dukascopy"]));
    assert_eq!(first["datasetHash"].as_str().map(str::len), Some(64));
    assert_eq!(first["config"]["history"]["symbol"], "EURUSD");

    let rerun = run_backtest(&state, &session, ts, ts + 20 * 60, "dukascopy").await;
    assert_eq!(
        rerun["resultHash"], first["resultHash"],
        "the same dataset hash reproduces the fixture result"
    );
    assert_eq!(rerun["datasetHash"], first["datasetHash"]);
    assert_eq!(rerun["sources"], first["sources"]);

    let changed = run_backtest(&state, &session, ts, ts + 20 * 60, "ctrader").await;
    assert_ne!(
        changed["datasetHash"], first["datasetHash"],
        "changing the source changes the dataset hash"
    );
    assert_eq!(changed["sources"], json!(["ctrader"]));
    assert_eq!(changed["resultHash"], first["resultHash"]);
}

#[tokio::test]
async fn statistics_reads_m1_through_the_history_reader() {
    let root = temp("stats");
    let history = root.join("history");
    let store = HistoryStore::new(&history);
    let from = 1_704_067_200; // 2024-01-01
    let bars: Vec<Bar> = (0..120)
        .map(|index| {
            let close = 1.10 + index as f64 * 0.00001;
            Bar {
                ts: from + index * 60,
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
        .write_batch("EURUSD", 2024, &batch("dukascopy", "duk", 1), &bars)
        .await
        .expect("history");
    let state = AppState::new(ocd::db::open_memory().await.expect("db"), "secret")
        .with_history_dir(&history);
    state.interest().set_source_instruments(
        SourceId::Oanda,
        &[Instrument {
            market_hours: None,
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            quote_currency: String::new(),
            margin_rate: 0.05,
        }],
    );
    let response = support::login_response(&state).await;
    assert_eq!(response.status(), StatusCode::OK);
    let session = support::session_cookie(&response);
    let response = support::call(
        &state,
        support::session_request(
            Method::POST,
            "/api/stats/query",
            Some(json!({
                "symbols": ["EURUSD"],
                "from": "2024-01-01",
                "to": "2024-01-02",
                "timezone": "UTC",
                "metric": "range",
                "group_by": "clock_hour",
                "aggregates": ["count"]
            })),
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = support::body(response).await;
    let groups = body["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 2, "two clock hours in 120 minutes: {body}");
    let count: f64 = groups
        .iter()
        .map(|group| group["aggregates"]["count"].as_f64().expect("count"))
        .sum();
    assert_eq!(count, 120.0, "statistics read the history store M1 bars");
}

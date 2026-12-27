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

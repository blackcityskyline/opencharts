//! 78.2 — replay paper trades are recorded in the lab account ledger with
//! replay time, linked to their session, hit SL/TP as bars reveal, survive the
//! end of the session and disappear with a discarded session.

mod support;
use support::{account_header, body, call, login_session, session_request};

use axum::http::{Method, StatusCode};
use ocd::{paper, AppState};
use serde_json::{json, Value};

fn bar(t: i64, o: f64, h: f64, l: f64, c: f64) -> Value {
    json!({ "t": t, "o": o, "h": h, "l": l, "c": c })
}

async fn start_replay(state: &AppState, session: &str, account: &str, date: &str) -> String {
    let created = call(
        state,
        session_request(
            Method::POST,
            "/api/replay/sessions",
            Some(json!({
                "accountId": account,
                "symbol": "EURUSD",
                "sessionDate": date
            })),
            session,
        ),
    )
    .await;
    assert_eq!(
        created.status(),
        StatusCode::OK,
        "{}",
        support::text(created).await
    );
    let created = body(created).await;
    created["id"].as_str().expect("session id").to_owned()
}

async fn advance(state: &AppState, session: &str, id: &str, bars: Vec<Value>) -> Value {
    let response = call(
        state,
        session_request(
            Method::POST,
            &format!("/api/replay/sessions/{id}/bars"),
            Some(json!({ "bars": bars })),
            session,
        ),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        support::text(response).await
    );
    body(response).await
}

async fn place_replay_order(
    state: &AppState,
    session: &str,
    account: &str,
    key: &str,
    stop: Option<f64>,
    take: Option<f64>,
) -> (StatusCode, Value) {
    let response = call(
        state,
        account_header(
            session_request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": key,
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.1,
                    "stop": stop,
                    "take": take
                })),
                session,
            ),
            account,
        ),
    )
    .await;
    let status = response.status();
    let value = body(response).await;
    (status, value)
}

async fn trades_for(state: &AppState, session: &str, account: &str) -> Vec<Value> {
    let response = call(
        state,
        session_request(
            Method::GET,
            &format!("/api/journal/trades?accounts={account}&limit=100"),
            None,
            session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    body(response).await["trades"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn replay_orders_use_replay_time_and_sl_tp_follow_the_revealed_bars() {
    let state = support::trading_state(&["EURUSD"]).await;
    let session = login_session(&state).await;
    let lab = support::paper_account(&state, &session).await;
    let replay = start_replay(&state, &session, &lab, "2023-11-14").await;

    let first_ts = 1_700_000_000;
    let view = advance(
        &state,
        &session,
        &replay,
        vec![bar(first_ts * 1000, 1.1000, 1.1005, 1.0995, 1.1000)],
    )
    .await;
    assert_eq!(view["status"], "active", "{view}");
    assert_eq!(
        view["cursorTimestamp"].as_i64(),
        Some(first_ts * 1000),
        "{view}"
    );

    let (status, placed) = place_replay_order(
        &state,
        &session,
        &lab,
        "replay-order-1",
        Some(1.0950),
        Some(1.1050),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");

    let trades = trades_for(&state, &session, &lab).await;
    assert_eq!(trades.len(), 1, "{trades:?}");
    assert_eq!(trades[0]["source"], "paper");
    assert_eq!(trades[0]["openedAt"], first_ts);
    assert_eq!(trades[0]["sessionId"], replay);
    assert_eq!(trades[0]["symbol"], "EURUSD");
    assert_eq!(trades[0]["initialStop"], 1.0950);
    assert_eq!(trades[0]["initialTake"], 1.1050);

    // The links spine carries session -> trade.
    let links = call(
        &state,
        session_request(
            Method::GET,
            &format!("/api/links?from=session:{replay}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(links.status(), StatusCode::OK);
    let links = body(links).await;
    assert!(
        links["links"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| {
                row["fromKind"] == "session"
                    && row["fromId"] == replay
                    && row["toKind"] == "trade"
                    && row["toId"] == trades[0]["id"]
            })),
        "{links}"
    );

    // The Terminal's default history does not show the replay trade.
    let terminal = call(
        &state,
        session_request(Method::GET, "/api/journal/trades", None, &session),
    )
    .await;
    assert_eq!(terminal.status(), StatusCode::OK);
    assert!(
        !support::text(terminal).await.contains("EURUSD"),
        "a replay paper trade leaked into the Terminal history"
    );

    // Live ticks do not drive the replay session: a live quote through the stop
    // leaves the position open until the replay bar reveals the low.
    paper::tick(&state, "EURUSD", 1.0940, 1.0942, first_ts + 10).await;
    let open = trades_for(&state, &session, &lab).await;
    assert_eq!(open[0]["status"], "open", "{open:?}");

    let second_ts = first_ts + 60;
    advance(
        &state,
        &session,
        &replay,
        vec![bar(second_ts * 1000, 1.1000, 1.1005, 1.0940, 1.0960)],
    )
    .await;
    let stopped = trades_for(&state, &session, &lab).await;
    assert_eq!(stopped[0]["status"], "closed", "{stopped:?}");
    assert_eq!(stopped[0]["closedAt"], second_ts);
    assert!(
        stopped[0]["net"].as_f64().is_some_and(|net| net < 0.0),
        "{stopped:?}"
    );

    // A second trade takes profit when its bar reveals the high.
    let (status, placed) = place_replay_order(
        &state,
        &session,
        &lab,
        "replay-order-2",
        Some(1.0900),
        Some(1.1050),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    let third_ts = first_ts + 120;
    advance(
        &state,
        &session,
        &replay,
        vec![bar(third_ts * 1000, 1.1000, 1.1060, 1.0995, 1.1040)],
    )
    .await;
    let trades = trades_for(&state, &session, &lab).await;
    let took = trades
        .iter()
        .find(|trade| trade["closedAt"] == third_ts)
        .expect("take-profit trade closed on the revealed bar");
    assert_eq!(took["status"], "closed");
    assert!(
        took["net"].as_f64().is_some_and(|net| net > 0.0),
        "{took:?}"
    );

    // Ending the session keeps the trades.
    let ended = call(
        &state,
        session_request(
            Method::POST,
            &format!("/api/replay/sessions/{replay}/end"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(ended.status(), StatusCode::OK);
    assert_eq!(body(ended).await["status"], "ended");
    assert_eq!(trades_for(&state, &session, &lab).await.len(), 2);

    // Starting another session and discarding it restores the lab book and
    // removes only that session's trades.
    let second = start_replay(&state, &session, &lab, "2023-11-15").await;
    advance(
        &state,
        &session,
        &second,
        vec![bar(
            (third_ts + 3600) * 1000,
            1.1000,
            1.1005,
            1.0995,
            1.1000,
        )],
    )
    .await;
    let (status, placed) =
        place_replay_order(&state, &session, &lab, "replay-order-3", None, None).await;
    assert_eq!(status, StatusCode::OK, "{placed}");
    let before = trades_for(&state, &session, &lab).await;
    assert_eq!(before.len(), 3, "{before:?}");
    let detail = body(
        call(
            &state,
            session_request(
                Method::GET,
                &format!("/api/lab/accounts/{lab}"),
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        detail["positions"].as_array().map(Vec::len),
        Some(1),
        "{detail}"
    );

    let discarded = call(
        &state,
        session_request(
            Method::DELETE,
            &format!("/api/replay/sessions/{second}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(
        discarded.status(),
        StatusCode::OK,
        "{}",
        support::text(discarded).await
    );
    let after = trades_for(&state, &session, &lab).await;
    assert_eq!(after.len(), 2, "{after:?}");
    assert!(
        after.iter().all(|trade| trade["sessionId"] != second),
        "{after:?}"
    );
    let detail = body(
        call(
            &state,
            session_request(
                Method::GET,
                &format!("/api/lab/accounts/{lab}"),
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        detail["positions"].as_array().map(Vec::len),
        Some(0),
        "discarding the session must remove its open position: {detail}"
    );
}

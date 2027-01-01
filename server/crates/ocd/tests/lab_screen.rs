//! 78.3 — the lab account screen keeps dated notes and editable tags, and the
//! journal API still exposes the same paper trades with their ledger levels.

mod support;
use support::{body, call, session_request};

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use ocd::AppState;
use serde_json::json;

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    support::session_cookie(&response)
}

fn with_account(mut request: Request<Body>, account: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    request
}

#[tokio::test]
async fn lab_notes_tags_and_paper_trade_levels_are_kept() {
    let state = support::trading_state(&["EURUSD"]).await;
    let session = login(&state).await;
    let lab = support::paper_account(&state, &session).await;

    // Tags can be edited after creation.
    let patched = call(
        &state,
        session_request(
            Method::PATCH,
            &format!("/api/accounts/{lab}"),
            Some(json!({ "tags": ["swing", "fx"] })),
            &session,
        ),
    )
    .await;
    assert_eq!(patched.status(), StatusCode::OK, "{}", support::text(patched).await);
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
    assert_eq!(detail["account"]["tags"], json!(["swing", "fx"]), "{detail}");
    assert_eq!(detail["notes"], json!([]), "{detail}");

    // Notes are dated rows per account and can be edited and deleted.
    let added = call(
        &state,
        session_request(
            Method::POST,
            &format!("/api/accounts/{lab}/notes"),
            Some(json!({ "body": "first read of the range" })),
            &session,
        ),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK, "{}", support::text(added).await);
    let added = body(added).await;
    let note_id = added["id"].as_str().expect("note id").to_owned();
    assert_eq!(added["body"], "first read of the range");
    assert!(added["ts"].as_i64().is_some_and(|ts| ts > 0), "{added}");

    let edited = call(
        &state,
        session_request(
            Method::PATCH,
            &format!("/api/accounts/{lab}/notes/{note_id}"),
            Some(json!({ "body": "second read" })),
            &session,
        ),
    )
    .await;
    assert_eq!(edited.status(), StatusCode::OK, "{}", support::text(edited).await);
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
    assert_eq!(detail["notes"][0]["body"], "second read", "{detail}");
    assert_eq!(detail["notes"][0]["id"], note_id, "{detail}");

    let deleted = call(
        &state,
        session_request(
            Method::DELETE,
            &format!("/api/accounts/{lab}/notes/{note_id}"),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK, "{}", support::text(deleted).await);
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
    assert_eq!(detail["notes"], json!([]), "{detail}");

    // A paper fill through the route is readable from the journal with the
    // `paper` source and keeps its ledger stop/take/result.
    state.announce(ocd::ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.0999,
        ask: 1.1000,
        ts: 1_000,
    });
    let placed = call(
        &state,
        with_account(
            session_request(
                Method::POST,
                "/api/trading/orders",
                Some(json!({
                    "idempotencyKey": "lab-screen-1",
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "market",
                    "lots": 0.1,
                    "stop": 1.0950,
                    "take": 1.1050
                })),
                &session,
            ),
            &lab,
        ),
    )
    .await;
    assert_eq!(placed.status(), StatusCode::OK, "{}", support::text(placed).await);
    let paper = body(
        call(
            &state,
            session_request(
                Method::GET,
                "/api/journal/trades?source=paper&limit=10",
                None,
                &session,
            ),
        )
        .await,
    )
    .await;
    let rows = paper["trades"].as_array().expect("paper trades");
    assert_eq!(rows.len(), 1, "{paper}");
    assert_eq!(rows[0]["source"], "paper");
    assert_eq!(rows[0]["initialStop"], 1.0950);
    assert_eq!(rows[0]["initialTake"], 1.1050);
    assert!(rows[0]["riskAmount"].as_f64().is_some_and(|risk| risk > 0.0), "{paper}");
}

//! 65.9 — HTTP quality report and MCP resource `history_coverage`.

mod support;

use std::{fs, path::PathBuf};

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
};
use ocd::{
    history::{Bar, HistoryStore, NewBatch},
    AppState,
};
use serde_json::{json, Value};
use std::net::SocketAddr;

fn temp(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("ocd-history-quality-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

async fn login(state: &AppState) -> String {
    let response = support::login_response(state).await;
    assert_eq!(response.status(), StatusCode::OK);
    support::session_cookie(&response)
}

async fn session_call(
    state: &AppState,
    uri: &str,
    body: Value,
    cookie: &str,
) -> axum::response::Response {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, format!("ocd_session={cookie}"))
        .body(Body::from(body.to_string()))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    support::call(state, request).await
}

async fn mint_read_token(state: &AppState) -> String {
    let cookie = login(state).await;
    let pinned = session_call(state, "/api/trading/pin", json!({"pin": "123456"}), &cookie).await;
    assert_eq!(pinned.status(), StatusCode::OK);
    let unlock = session_call(
        state,
        "/api/trading/unlock",
        json!({"pin": "123456"}),
        &cookie,
    )
    .await;
    assert_eq!(unlock.status(), StatusCode::OK);
    let trading = unlock
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .strip_prefix("ocd_trading=")
        .expect("cookie name")
        .to_owned();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/api-tokens")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::COOKIE,
            format!("ocd_session={cookie}; ocd_trading={trading}"),
        )
        .body(Body::from(
            json!({"label": "quality-check", "scopes": ["read"]}).to_string(),
        ))
        .expect("request");
    let payload = support::body(support::call(state, request).await).await;
    payload["token"]
        .as_str()
        .unwrap_or_else(|| panic!("mint failed: {payload}"))
        .to_owned()
}

async fn mcp(state: &AppState, token: &str, method: &str, params: Value) -> Value {
    let request = support::bearer_request(
        Method::POST,
        "/mcp",
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})),
        token,
    );
    support::body(support::call(state, request).await).await
}

#[tokio::test]
async fn quality_routes_and_mcp_resource_expose_the_report() {
    let root = temp("report");
    let store = HistoryStore::new(&root);
    let start = 1_704_067_200;
    let mut bars: Vec<Bar> = (0..20)
        .map(|index| {
            let close = 1.10 + (index % 5) as f64 * 0.0001;
            Bar {
                ts: start + index * 60,
                o: close,
                h: close + 0.0001,
                l: close - 0.0001,
                c: close,
                v: 1.0,
                n_ticks: 1,
            }
        })
        .collect();
    // A 20-minute gap then a large jump.
    for index in 0..20 {
        let close = 1.20 + (index % 5) as f64 * 0.0001;
        bars.push(Bar {
            ts: start + (40 + index) * 60,
            o: close,
            h: close + 0.0001,
            l: close - 0.0001,
            c: close,
            v: 1.0,
            n_ticks: 1,
        });
    }
    store
        .write_batch(
            "EURUSD",
            2024,
            &NewBatch {
                source: "dukascopy",
                venue: "test",
                symbol_in_source: "EUR_USD",
                price_side: "mid",
                tf: "1m",
                batch_id: "quality",
                imported_at: 1,
            },
            &bars,
        )
        .await
        .expect("history");
    let state =
        AppState::new(ocd::db::open_memory().await.expect("db"), "secret").with_history_dir(&root);
    let session = login(&state).await;
    let response = support::call(
        &state,
        support::session_request(
            Method::GET,
            &format!(
                "/api/history/quality?symbol=EURUSD&from={}&to={}",
                start,
                start + 3600
            ),
            None,
            &session,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = support::body(response).await;
    assert!(!body["gaps"].as_array().expect("gaps").is_empty(), "{body}");
    assert!(
        !body["jumps"].as_array().expect("jumps").is_empty(),
        "{body}"
    );
    assert!(
        !body["coverage"].as_array().expect("coverage").is_empty(),
        "{body}"
    );

    let token = mint_read_token(&state).await;
    let listed = mcp(&state, &token, "resources/list", json!({})).await;
    assert!(
        listed["result"]["resources"]
            .as_array()
            .expect("resources")
            .iter()
            .any(|resource| resource["name"] == "history_coverage"),
        "{listed}"
    );
    let read = mcp(
        &state,
        &token,
        "resources/read",
        json!({"uri": "ocd://history/coverage"}),
    )
    .await;
    assert!(read.get("error").is_none(), "{read}");
    let text = read["result"]["contents"][0]["text"]
        .as_str()
        .expect("resource text");
    assert!(text.contains("EURUSD") && text.contains("gaps"), "{text}");
}

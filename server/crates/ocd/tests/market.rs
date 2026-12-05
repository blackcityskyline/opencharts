//! `/api/symbols` and `/api/candles`: auth, the M1 cache and the
//! "OANDA not configured" fallback.

use std::net::SocketAddr;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    db,
    oanda::{Candle, Instrument},
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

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
    ocd::app(state.clone())
        .oneshot(request)
        .await
        .expect("router")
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
        .expect("pair")
        .strip_prefix("ocd_session=")
        .expect("cookie")
        .to_owned()
}

fn learn(state: &AppState) {
    state.interest().set_instruments(&[Instrument {
        name: "EUR_USD".to_owned(),
        kind: "CURRENCY".to_owned(),
        display_name: "EUR/USD".to_owned(),
        display_precision: 5,
        margin_rate: 0.05,
    }]);
}

fn candle(time: i64, close: f64) -> Candle {
    Candle {
        time,
        open: close - 0.1,
        high: close + 0.1,
        low: close - 0.2,
        close,
        volume: 3,
    }
}

async fn body_json<T: serde::de::DeserializeOwned>(response: Response) -> T {
    let bytes = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    serde_json::from_slice(&bytes).expect("json")
}

#[tokio::test]
async fn a_tracked_symbol_is_served_from_the_m1_cache() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    state.interest().set_base(["EUR_USD".to_owned()]);
    ocd::candles::upsert(
        &state.pool,
        "EUR_USD",
        &[candle(60, 1.0), candle(120, 1.1), candle(180, 1.2)],
    )
    .await
    .expect("cache");

    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m&fromMs=60000&toMs=240000&limit=10",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let candles: Vec<Candle> = body_json(response).await;
    assert_eq!(
        candles.iter().map(|c| c.time).collect::<Vec<_>>(),
        [60, 120, 180]
    );
    assert_eq!(candles.last().map(|c| c.close), Some(1.2));
}

#[tokio::test]
async fn the_requested_window_is_applied_to_the_cache() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    state.interest().set_base(["EUR_USD".to_owned()]);
    ocd::candles::upsert(
        &state.pool,
        "EUR_USD",
        &[candle(60, 1.0), candle(120, 1.1), candle(180, 1.2)],
    )
    .await
    .expect("cache");

    let token = login(&state).await;
    // [120s, 180s): the middle bar only; `toMs` is exclusive.
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m&fromMs=120000&toMs=180000",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let candles: Vec<Candle> = body_json(response).await;
    assert_eq!(candles.iter().map(|c| c.time).collect::<Vec<_>>(), [120]);
}

#[tokio::test]
async fn a_window_the_cache_does_not_cover_goes_upstream() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    state.interest().set_base(["EUR_USD".to_owned()]);
    ocd::candles::upsert(&state.pool, "EUR_USD", &[candle(60, 1.0), candle(120, 1.1)])
        .await
        .expect("cache");

    let token = login(&state).await;
    // The request covers minutes the cache has never seen.
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m&fromMs=60000&toMs=360000",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_tracked_symbol_is_resolved_through_the_instrument_list() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    state.interest().set_instruments(&[Instrument {
        name: "WTICO_USD".to_owned(),
        kind: "CFD".to_owned(),
        display_name: "West Texas Oil".to_owned(),
        display_precision: 2,
        margin_rate: 0.1,
    }]);
    state.interest().set_base(["WTICOUSD".to_owned()]);
    ocd::candles::upsert(
        &state.pool,
        "WTICO_USD",
        &[candle(60, 1.0), candle(120, 1.1)],
    )
    .await
    .expect("cache");

    let token = login(&state).await;
    // The terminal name goes through the list and hits the WTICO_USD cache.
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=WTICOUSD&timeframe=1m&fromMs=60000&toMs=180000",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let candles: Vec<Candle> = body_json(response).await;
    assert_eq!(
        candles.iter().map(|c| c.time).collect::<Vec<_>>(),
        [60, 120]
    );
}

#[tokio::test]
async fn a_symbol_missing_from_the_list_is_rejected_not_guessed() {
    // The instrument fetch has not landed yet: nothing may be guessed.
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = body_json(response).await;
    assert_eq!(body["error"]["code"], "unknown_symbol");
}

#[tokio::test]
async fn untracked_symbols_need_an_upstream_client() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    let token = login(&state).await;

    let candles = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(candles.status(), StatusCode::SERVICE_UNAVAILABLE);

    let symbols = call(
        &state,
        request(Method::GET, "/api/symbols", None, Some(&token)),
    )
    .await;
    assert_eq!(symbols.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn market_data_requires_a_session() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=1m",
            None,
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

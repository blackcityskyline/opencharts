//! `/api/symbols` and `/api/candles`: auth, the M1 cache and the
//! "OANDA not configured" fallback.

use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use ocd::{
    db,
    oanda::{Candle, Instrument},
    source::SourceId,
    AppState, ServerEvent,
};
use tokio::net::TcpListener;

const SPOT_INFO: &str = include_str!("../../../fixtures/binance-spot-exchangeinfo.json");
const SPOT_KLINES: &str = include_str!("../../../fixtures/binance-spot-klines.json");

/// Serves the captured Binance listing and klines by path.
async fn mock_binance() -> SocketAddr {
    use axum::{http::Uri, routing::get, Router};

    async fn reply(uri: Uri) -> &'static str {
        if uri.path().contains("klines") {
            SPOT_KLINES
        } else {
            SPOT_INFO
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(get(reply)))
            .await
            .expect("serve");
    });
    addr
}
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
        market_hours: None,
        name: "EUR_USD".to_owned(),
        kind: "CURRENCY".to_owned(),
        display_name: "EUR/USD".to_owned(),
        display_precision: 5,
        quote_currency: String::new(),
        margin_rate: 0.05,
    }]);
}

fn crypto(name: &str) -> Instrument {
    Instrument {
        market_hours: None,
        name: name.to_owned(),
        kind: "CRYPTO".to_owned(),
        display_name: name.to_owned(),
        display_precision: 2,
        quote_currency: String::new(),
        margin_rate: 1.0,
    }
}

/// Accepts connections and never answers: a venue that would hang a handler
/// which fetched lists per request.
async fn hanging_venue() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                drop(stream);
            });
        }
    });
    addr
}

/// The captured spot list once, then 500 forever; `calls` counts requests.
async fn flaky_venue() -> (SocketAddr, Arc<AtomicUsize>) {
    use axum::{extract::State, response::IntoResponse, routing::get, Router};

    async fn reply(State(calls): State<Arc<AtomicUsize>>) -> impl IntoResponse {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            (StatusCode::OK, SPOT_INFO)
        } else {
            (StatusCode::INTERNAL_SERVER_ERROR, "")
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = Router::new().fallback(get(reply)).with_state(calls.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
    (addr, calls)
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
        market_hours: None,
        name: "WTICO_USD".to_owned(),
        kind: "CFD".to_owned(),
        display_name: "West Texas Oil".to_owned(),
        display_precision: 2,
        quote_currency: String::new(),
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

/// Captured from the real practice API; served for every request.
const OANDA_CANDLES: &str = include_str!("../../../fixtures/oanda-eurusd-m15.json");

/// A one-endpoint OANDA stand-in, so the proxy path is exercised for real.
async fn mock_oanda() -> SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{OANDA_CANDLES}",
                    OANDA_CANDLES.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    addr
}

async fn state_with_upstream() -> AppState {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let base = format!("http://{}", mock_oanda().await);
    state.set_oanda(
        ocd::oanda::OandaClient::new("token", "account", ocd::oanda::OandaEnv::Practice)
            .with_base(base),
    );
    learn(&state);
    state
}

#[tokio::test]
async fn a_timeframe_is_accepted_in_both_spellings() {
    let state = state_with_upstream().await;
    let token = login(&state).await;
    for timeframe in ["M15", "15m"] {
        let response = call(
            &state,
            request(
                Method::GET,
                &format!("/api/candles?symbol=EURUSD&timeframe={timeframe}&limit=3"),
                None,
                Some(&token),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{timeframe}");
        let candles: Vec<Candle> = body_json(response).await;
        assert_eq!(candles.len(), 3, "{timeframe}");
    }
}

#[tokio::test]
async fn an_unknown_timeframe_is_a_client_error() {
    let state = state_with_upstream().await;
    let token = login(&state).await;
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=EURUSD&timeframe=7x&limit=3",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = body_json(response).await;
    assert_eq!(body["error"]["code"], "unknown_timeframe");
    let message = body["error"]["message"].as_str().expect("message");
    assert!(message.contains("7x"), "{message}");
    assert!(message.contains("15m"), "{message}");
}

#[tokio::test]
async fn symbols_answer_at_once_and_name_a_pending_venue() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    // Spot's list has landed; perp points at a venue that never answers.
    state.add_source(Arc::new(
        ocd::binance::BinanceSource::spot().with_base("http://127.0.0.1:9"),
    ));
    state.add_source(Arc::new(
        ocd::binance::BinanceSource::perp().with_base(format!("http://{}", hanging_venue().await)),
    ));
    state
        .interest()
        .set_source_instruments(SourceId::BinanceSpot, &[crypto("BTCUSDT")]);

    let token = login(&state).await;
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        call(
            &state,
            request(Method::GET, "/api/symbols", None, Some(&token)),
        ),
    )
    .await
    .expect("no venue was fetched on the request");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("x-ocd-pending")
            .expect("pending header")
            .to_str()
            .expect("ascii"),
        "binance:perp"
    );
    let symbols: Vec<Value> = body_json(response).await;
    assert!(symbols
        .iter()
        .any(|symbol| symbol["name"] == "binance:BTCUSDT"));
    assert!(symbols
        .iter()
        .all(|symbol| symbol["name"] != "binance:BTCUSDT.P"));
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_last_good_list() {
    let (addr, calls) = flaky_venue().await;
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let source = Arc::new(ocd::binance::BinanceSource::spot().with_base(format!("http://{addr}")));
    state.add_source(source.clone());

    let interest = state.interest();
    ocd::pricing::learn_instruments(
        source.as_ref(),
        &interest,
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .await;
    assert!(interest.id_of("binance:BTCUSDT").is_some());

    let refreshing = source.clone();
    let background = interest.clone();
    tokio::spawn(async move {
        ocd::pricing::refresh_instruments(
            refreshing.as_ref(),
            &background,
            Duration::from_millis(20),
            Duration::from_millis(10),
        )
        .await;
    });
    for _ in 0..200 {
        if calls.load(Ordering::SeqCst) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(calls.load(Ordering::SeqCst) >= 2, "the refresh ran");

    // The failed refresh changed nothing: the old list still resolves and
    // `/api/symbols` still serves it without a pending header.
    assert!(interest.id_of("binance:BTCUSDT").is_some());
    let token = login(&state).await;
    let response = call(
        &state,
        request(Method::GET, "/api/symbols", None, Some(&token)),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the old list still serves"
    );
    assert!(response.headers().get("x-ocd-pending").is_none());
    let symbols: Vec<Value> = body_json(response).await;
    assert!(symbols
        .iter()
        .any(|symbol| symbol["name"] == "binance:BTCUSDT"));
}

#[tokio::test]
async fn each_venue_answers_for_its_own_timeframes() {
    // `3m`, `2h` and `8h` are Binance charts, but the handler gated on the
    // OANDA list before it looked at the venue and rejected them (26.8).
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    let source = Arc::new(
        ocd::binance::BinanceSource::spot().with_base(format!("http://{}", mock_binance().await)),
    );
    state.add_source(source.clone());
    let interest = state.interest();
    ocd::pricing::learn_instruments(
        source.as_ref(),
        &interest,
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .await;
    assert!(interest.id_of("binance:BTCUSDT").is_some());

    let token = login(&state).await;
    for timeframe in ["3m", "2h", "8h"] {
        let response = call(
            &state,
            request(
                Method::GET,
                &format!("/api/candles?symbol=binance:BTCUSDT&timeframe={timeframe}&limit=3"),
                None,
                Some(&token),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{timeframe}");
        let candles: Vec<Candle> = body_json(response).await;
        assert_eq!(candles.len(), 3, "{timeframe}");
    }

    // An interval that venue lacks is a 400 naming the venue.
    let response = call(
        &state,
        request(
            Method::GET,
            "/api/candles?symbol=binance:BTCUSDT&timeframe=45m&limit=3",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = body_json(response).await;
    assert_eq!(body["error"]["code"], "unknown_timeframe");
    let message = body["error"]["message"].as_str().expect("message");
    assert!(message.contains("for binance"), "{message}");
}

#[tokio::test]
async fn quotes_are_the_last_tick_per_symbol_and_unknowns_are_omitted() {
    let state = AppState::new(db::open_memory().await.expect("db"), "secret");
    learn(&state);
    let token = login(&state).await;

    state.announce(ServerEvent::Tick {
        instrument: "EURUSD".to_owned(),
        bid: 1.1,
        ask: 1.2,
        ts: 1_700_000_000,
    });
    state.announce(ServerEvent::Tick {
        instrument: "XAUUSD".to_owned(),
        bid: 2_400.0,
        ask: 2_400.5,
        ts: 1_700_000_001,
    });

    let response = call(
        &state,
        request(
            Method::GET,
            "/api/quotes?symbols=EURUSD,NOSUCH,XAUUSD",
            None,
            Some(&token),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("body"),
    )
    .expect("json");
    assert_eq!(
        body,
        json!([
            { "symbol": "EURUSD", "bid": 1.1, "ask": 1.2, "ts": 1_700_000_000 },
            { "symbol": "XAUUSD", "bid": 2400.0, "ask": 2400.5, "ts": 1_700_000_001 },
        ])
    );
}

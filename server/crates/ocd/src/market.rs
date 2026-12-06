//! Market-data endpoints (docs/BACKEND.md → Market data).
//!
//! `/api/symbols` and `/api/candles` proxy OANDA so the browser never holds the
//! token. M1 candles for `OCD_SYMBOLS` come from the SQLite cache; everything
//! else, and any Miss, goes upstream with the same paging rule as the client.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;

use crate::{
    auth::ApiError,
    candles, now_seconds,
    oanda::{self, Candle, CandleRequest, Symbol},
    AppState,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandleQuery {
    pub symbol: String,
    pub timeframe: String,
    pub limit: Option<usize>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

pub async fn symbols(State(state): State<AppState>) -> Result<Json<Vec<Symbol>>, ApiError> {
    let client = state.oanda().ok_or_else(not_configured)?;
    let symbols = client
        .symbols()
        .await
        .map_err(|error| upstream("symbols", error))?;
    Ok(Json(symbols))
}

pub async fn candles(
    State(state): State<AppState>,
    Query(query): Query<CandleQuery>,
) -> Result<Json<Vec<Candle>>, ApiError> {
    let Some(granularity) = oanda::granularity(&query.timeframe) else {
        return Err(unknown_timeframe(&query.timeframe));
    };
    let Some(instrument) = state.interest().instrument(&query.symbol) else {
        return Err(unknown_symbol(&query.symbol));
    };

    if granularity == "M1" && state.interest().is_base(&instrument) {
        let cached = candles::read(
            &state.pool,
            &instrument,
            query.from_ms,
            query.to_ms,
            query.limit,
        )
        .await
        .map_err(ApiError::internal)?;
        if candles::covers(
            &cached,
            query.from_ms,
            query.to_ms,
            query.limit,
            now_seconds(),
        ) {
            return Ok(Json(cached));
        }
    }

    let client = state.oanda().ok_or_else(not_configured)?;
    let request = CandleRequest {
        instrument,
        timeframe: query.timeframe,
        limit: query.limit,
        from_ms: query.from_ms,
        to_ms: query.to_ms,
    };
    let candles = client
        .candles(&request)
        .await
        .map_err(|error| upstream("candles", error))?;
    Ok(Json(candles))
}

fn unknown_symbol(symbol: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "unknown_symbol",
        format!("{symbol} is not in the OANDA instrument list"),
    )
}

fn unknown_timeframe(timeframe: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "unknown_timeframe",
        format!(
            "unknown timeframe {timeframe}; accepted: {}",
            oanda::accepted_timeframes()
        ),
    )
}

fn not_configured() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "oanda_not_configured",
        "OANDA_TOKEN and OANDA_ACCOUNT_ID are not set",
    )
}

fn upstream(what: &'static str, error: oanda::OandaError) -> ApiError {
    tracing::error!(%error, "OANDA {what} failed");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "oanda_error",
        "upstream market data failed",
    )
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use axum::{
        body::{to_bytes, Body},
        http::{header, Request, StatusCode},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tower::ServiceExt;

    use super::*;

    /// Captured from the real practice API; served for every request.
    const CANDLES: &str = include_str!("../../../fixtures/oanda-eurusd-m15.json");

    async fn mock_oanda() -> SocketAddr {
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
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{CANDLES}",
                        CANDLES.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        addr
    }

    async fn state() -> AppState {
        let state = AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        let base = format!("http://{}", mock_oanda().await);
        state.set_oanda(
            oanda::OandaClient::new("token", "account", oanda::OandaEnv::Practice).with_base(base),
        );
        state.interest().set_instruments(&[oanda::Instrument {
            name: "EUR_USD".to_owned(),
            kind: "CURRENCY".to_owned(),
            display_name: "EUR/USD".to_owned(),
            display_precision: 5,
            margin_rate: 0.05,
        }]);
        // A session row is enough; login is covered by its own tests.
        sqlx::query(
            "INSERT INTO sessions (token, created_at, expires_at) VALUES ('test', 0, 9999999999)",
        )
        .execute(&state.pool)
        .await
        .expect("session");
        state
    }

    fn candles_request(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .header(header::COOKIE, "ocd_session=test")
            .body(Body::empty())
            .expect("request")
    }

    #[tokio::test]
    async fn both_timeframe_spellings_return_bars() {
        let state = state().await;
        for timeframe in ["M15", "15m"] {
            let response = crate::app(state.clone())
                .oneshot(candles_request(&format!(
                    "/api/candles?symbol=EURUSD&timeframe={timeframe}&limit=3"
                )))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK, "{timeframe}");
            let body = to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            let candles: Vec<Candle> = serde_json::from_slice(&body).expect("candles");
            assert_eq!(candles.len(), 3, "{timeframe}");
        }
    }

    #[tokio::test]
    async fn an_unknown_timeframe_is_a_client_error() {
        let state = state().await;
        let response = crate::app(state)
            .oneshot(candles_request(
                "/api/candles?symbol=EURUSD&timeframe=7x&limit=3",
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let error: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(error["error"]["code"], "unknown_timeframe");
        let message = error["error"]["message"].as_str().expect("message");
        assert!(message.contains("7x"), "{message}");
        assert!(message.contains("15m"), "{message}");
    }
}

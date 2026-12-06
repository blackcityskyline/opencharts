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

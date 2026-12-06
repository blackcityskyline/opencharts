//! Market-data endpoints (docs/BACKEND.md → Market data).
//!
//! `/api/symbols` and `/api/candles` proxy every configured venue so the
//! browser never holds a token. M1 candles for the tracked OANDA symbols come
//! from the SQLite cache; everything else, and any Miss, goes upstream through
//! the source the resolver picks (docs/ROADMAP.md → 25.8).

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
    let sources = state.sources();
    if sources.is_empty() {
        return Err(not_configured());
    }
    // One venue failing (a regional block, a 5xx) must not empty the list:
    // log it and serve the rest.
    let mut symbols = Vec::new();
    let mut served = 0;
    let mut last_error = None;
    for source in sources {
        match source.instruments().await {
            Ok(instruments) => {
                symbols.extend(source.symbols(&instruments));
                served += 1;
            }
            Err(error) => {
                tracing::warn!(
                    source = source.id().venue(),
                    market = source.id().market(),
                    %error,
                    "instrument list unavailable"
                );
                last_error = Some(error);
            }
        }
    }
    if served == 0 {
        return Err(upstream(
            "symbols",
            last_error.unwrap_or_else(|| "no source answered".to_owned()),
        ));
    }
    Ok(Json(symbols))
}

pub async fn candles(
    State(state): State<AppState>,
    Query(query): Query<CandleQuery>,
) -> Result<Json<Vec<Candle>>, ApiError> {
    let Some(granularity) = oanda::granularity(&query.timeframe) else {
        return Err(unknown_timeframe(&query.timeframe));
    };
    // The resolver names the source; a halted listing is not in it, so it is
    // rejected exactly like a symbol that does not exist (24.4, 25.8).
    let Some((source_id, instrument, _)) = state.interest().entry(&query.symbol) else {
        return Err(unknown_symbol(&query.symbol));
    };
    if source_id == crate::source::SourceId::Oanda
        && granularity == "M1"
        && state.interest().is_base(&instrument)
    {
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

    let source = state.source(source_id).ok_or_else(not_configured)?;
    if !source.accepts(&query.timeframe) {
        return Err(unknown_timeframe(&query.timeframe));
    }
    let request = CandleRequest {
        instrument,
        timeframe: query.timeframe,
        limit: query.limit,
        from_ms: query.from_ms,
        to_ms: query.to_ms,
    };
    let candles = source
        .candles(request)
        .await
        .map_err(|error| upstream("candles", error.to_owned()))?;
    Ok(Json(candles))
}

fn unknown_symbol(symbol: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "unknown_symbol",
        format!("{symbol} is not in any instrument list"),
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
        "source_not_configured",
        "no market source is configured for this symbol",
    )
}

fn upstream(what: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(%error, "market data {what} failed");
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "upstream_error",
        "upstream market data failed",
    )
}

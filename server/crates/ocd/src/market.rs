//! Market-data endpoints (docs/BACKEND.md → Market data).
//!
//! `/api/symbols` and `/api/candles` proxy every configured venue so the
//! browser never holds a token. M1 candles for the tracked OANDA symbols come
//! from the SQLite cache; everything else, and any Miss, goes upstream through
//! the source the resolver picks (docs/ROADMAP.md → 25.8).

use axum::{
    extract::{Query, State},
    http::{header::HeaderName, HeaderMap, HeaderValue, StatusCode},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    auth::ApiError,
    candles, now_seconds,
    oanda::{self, Candle, CandleRequest, Symbol},
    source::MarketSource,
    AppState,
};

/// One symbol's last known top of book.
#[derive(Debug, Serialize)]
pub struct Quote {
    pub symbol: String,
    pub bid: f64,
    pub ask: f64,
    pub ts: i64,
}

#[derive(Debug, Deserialize)]
pub struct QuoteQuery {
    /// Comma-separated terminal ids (`EURUSD`, `bybit:BTCUSDT`).
    pub symbols: String,
}

/// Last tick per symbol, from the bus. An unknown id is omitted — answering
/// zero would be a quote the browser then paints as `0.00000` (28.4).
pub async fn quotes(
    State(state): State<AppState>,
    Query(query): Query<QuoteQuery>,
) -> Json<Vec<Quote>> {
    let quotes = query
        .symbols
        .split(',')
        .map(str::trim)
        .filter(|symbol| !symbol.is_empty())
        .filter_map(|symbol| {
            // Accept the venue spelling as well as the terminal id: the bus is
            // keyed by the id a socket's ticks carry.
            let id = state
                .interest()
                .id_of(symbol)
                .unwrap_or_else(|| symbol.to_owned());
            state.ticks().latest(&id).map(|tick| Quote {
                symbol: symbol.to_owned(),
                bid: tick.bid,
                ask: tick.ask,
                ts: tick.ts,
            })
        })
        .collect();
    Json(quotes)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandleQuery {
    pub symbol: String,
    pub timeframe: String,
    pub limit: Option<usize>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
}

pub async fn symbols(
    State(state): State<AppState>,
) -> Result<(HeaderMap, Json<Vec<Symbol>>), ApiError> {
    let sources = state.sources();
    if sources.is_empty() {
        return Err(not_configured());
    }
    // The lists live in `Interest` and refresh in the background: fetching a
    // ~10 MB exchangeInfo per request was the request's own timeout (26.7).
    // A venue whose first list has not landed is absent, and the header says
    // which ones; a venue that failed a refresh keeps serving its old list.
    let interest = state.interest();
    let mut symbols = Vec::new();
    let mut pending = Vec::new();
    for source in sources {
        let id = source.id();
        match interest.cached_instruments(id) {
            Some(instruments) => symbols.extend(source.symbols(&instruments)),
            None => pending.push(format!("{}:{}", id.venue(), id.market())),
        }
    }
    let mut headers = HeaderMap::new();
    if !pending.is_empty() {
        headers.insert(
            HeaderName::from_static("x-ocd-pending"),
            HeaderValue::from_str(&pending.join(",")).expect("header value"),
        );
    }
    Ok((headers, Json(symbols)))
}

pub async fn candles(
    State(state): State<AppState>,
    Query(query): Query<CandleQuery>,
) -> Result<Json<Vec<Candle>>, ApiError> {
    // The resolver names the source; a halted listing is not in it, so it is
    // rejected exactly like a symbol that does not exist (24.4, 25.8).
    let Some((source_id, instrument, _)) = state.interest().entry(&query.symbol) else {
        return Err(unknown_symbol(&query.symbol));
    };
    if source_id == crate::source::SourceId::Oanda
        && oanda::granularity(&query.timeframe) == Some("M1")
        && state.interest().is_base(&instrument)
    {
        let cached = candles::read(
            state.reader(),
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
    // Each venue answers for its own intervals; the global OANDA list used to
    // reject `3m`/`45m` before the venue was even consulted (26.8).
    if !source.accepts(&query.timeframe) {
        return Err(unknown_timeframe(&query.timeframe, source.as_ref()));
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

fn unknown_timeframe(timeframe: &str, source: &dyn MarketSource) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "unknown_timeframe",
        format!(
            "unknown timeframe {timeframe} for {}; accepted: {}",
            source.id().venue(),
            source.timeframes().join(", ")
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

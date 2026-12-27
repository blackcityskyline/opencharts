//! HTTP surface of the history reader (65.7a/65.7).

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use chrono::NaiveDate;
use serde::Deserialize;

use crate::{
    archive::Archive,
    auth::ApiError,
    history::SeriesInfo,
    history_quality::{self, QualityReport},
    history_read, AppState,
};

pub async fn symbols(State(state): State<AppState>) -> Result<Json<Vec<SeriesInfo>>, ApiError> {
    state
        .history()
        .list_series()
        .await
        .map(Json)
        .map_err(|error| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", error))
}

#[derive(Deserialize)]
pub struct ReadQuery {
    pub symbol: String,
    #[serde(default = "default_tf")]
    pub tf: String,
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub adjust: Option<bool>,
    #[serde(default)]
    pub source: Option<String>,
}

fn default_tf() -> String {
    "1m".to_owned()
}

pub async fn read(
    State(state): State<AppState>,
    Query(query): Query<ReadQuery>,
) -> Result<Json<history_read::HistoryReadResult>, ApiError> {
    let mode = history_read::ReadMode::parse(query.mode.as_deref())
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.code, error.message))?;
    let archive = Archive::new(state.reader().clone());
    let result = history_read::history_read(
        &state.history(),
        Some(&archive),
        &history_read::ReadRequest {
            symbol: query.symbol,
            timeframe: query.tf,
            from: query.from,
            to: query.to,
            mode,
            adjust: query.adjust.unwrap_or(false),
            source: query.source,
        },
    )
    .await
    .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.code, error.message))?;
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct QualityQuery {
    pub symbol: String,
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    /// Comma-separated `YYYY-MM-DD` holiday dates.
    #[serde(default)]
    pub holidays: Option<String>,
}

pub async fn quality(
    State(state): State<AppState>,
    Query(query): Query<QualityQuery>,
) -> Result<Json<QualityReport>, ApiError> {
    let holidays: Vec<NaiveDate> = query
        .holidays
        .as_deref()
        .map(|text| {
            text.split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| {
                    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
                        ApiError::new(
                            StatusCode::BAD_REQUEST,
                            "bad_request",
                            format!("holiday {value:?} must be YYYY-MM-DD"),
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let sessions = crate::sessions::load(&state.pool, &state.sessions_config()).await;
    let session = match query.session.as_deref() {
        Some(id) => Some(sessions.get(id).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("unknown session {id:?}"),
            )
        })?),
        None => None,
    };
    history_quality::report(
        &state,
        &query.symbol,
        query.source.as_deref(),
        query.from,
        query.to,
        session,
        &holidays,
    )
    .await
    .map(Json)
}

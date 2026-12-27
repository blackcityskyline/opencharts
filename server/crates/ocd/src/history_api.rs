//! HTTP surface of the history reader (65.7a/65.7).

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;

use crate::{archive::Archive, auth::ApiError, history::SeriesInfo, history_read, AppState};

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

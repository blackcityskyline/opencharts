//! History quality report (docs/ROADMAP.md → 65.9): reads one series from the
//! history store, compares it with the live archive on their overlap, and
//! hands both to the pure `oc_core::history_quality` report.

use chrono::NaiveDate;
use serde::Serialize;

use crate::{
    archive::Archive,
    auth::ApiError,
    history::{DatasetKind, HistoryStore, ReadBar},
    AppState,
};

pub use oc_core::history_quality::{
    DayCoverage, OverlapComparison, PriceJump, QualityGap, QualityOptions, QualityReport,
};

fn read_bars(bars: Vec<crate::history::Bar>) -> Vec<ReadBar> {
    bars.into_iter()
        .map(|bar| ReadBar {
            time: bar.ts,
            open: bar.o,
            high: bar.h,
            low: bar.l,
            close: bar.c,
            volume: bar.v,
        })
        .collect()
}

pub async fn report(
    state: &AppState,
    symbol: &str,
    source: Option<&str>,
    from: i64,
    to: i64,
    session: Option<&oc_core::sessions::Session>,
    holidays: &[NaiveDate],
) -> Result<QualityReport, ApiError> {
    if to <= from {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_REQUEST,
            "bad_request",
            "`to` must be after `from`",
        ));
    }
    let store: HistoryStore = state.history();
    let series = store
        .list_series()
        .await
        .map_err(ApiError::internal)?
        .into_iter()
        .find(|series| series.symbol.eq_ignore_ascii_case(symbol))
        .ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "unknown_symbol",
                format!("no history series for {symbol:?}"),
            )
        })?;
    let source = match source {
        Some(source) => {
            if !series.sources.iter().any(|known| known == source) {
                return Err(ApiError::new(
                    axum::http::StatusCode::BAD_REQUEST,
                    "bad_request",
                    format!(
                        "history source {source:?} has no data for {}",
                        series.symbol
                    ),
                ));
            }
            source.to_owned()
        }
        None => series.sources.first().cloned().ok_or_else(|| {
            ApiError::new(
                axum::http::StatusCode::BAD_REQUEST,
                "bad_request",
                format!("history series {} has no sources", series.symbol),
            )
        })?,
    };
    let kind = store
        .source_kind(&series.symbol, &source)
        .await
        .map_err(ApiError::internal)?
        .unwrap_or(series.kind);
    let history = read_bars(
        store
            .read_m1(&series.symbol, &source, from, to)
            .await
            .map_err(ApiError::internal)?,
    );
    let live = if kind == DatasetKind::LiveExtendable {
        let archive = Archive::new(state.reader().clone());
        let (live_source, native) = crate::archive::split_id(symbol);
        let candles = archive
            .read(live_source, native, from, to, crate::archive::Timeframe::M1)
            .await
            .map_err(ApiError::internal)?;
        let bars: Vec<ReadBar> = candles
            .into_iter()
            .map(|bar| ReadBar {
                time: bar.time,
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
            })
            .collect();
        if bars.is_empty() {
            None
        } else {
            Some(bars)
        }
    } else {
        None
    };
    let expected = session
        .map(|session| {
            chrono::DateTime::from_timestamp(from, 0)
                .map(|moment| {
                    let (start, end) = session.window(moment.date_naive());
                    ((end - start) / 60).max(0) as usize
                })
                .unwrap_or(1440)
        })
        .unwrap_or(1440);
    let options = QualityOptions {
        expected_minutes_per_day: expected,
        ..QualityOptions::default()
    };
    Ok(oc_core::history_quality::quality_report(
        &series.symbol,
        &history,
        live.as_deref(),
        holidays,
        &options,
    ))
}

#[derive(Serialize)]
pub struct CoverageBundle {
    pub reports: Vec<QualityReport>,
}

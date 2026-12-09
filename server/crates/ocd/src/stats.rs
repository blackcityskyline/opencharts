//! `GET /api/stats/range` (docs/ROADMAP.md → 38.4).
//!
//! Reads M1 bars from the archive and folds them per session hour; the maths
//! lives in `oc_core::stats`, the session windows in `oc_core::sessions`.
//!
//! Example: `?symbols=EURUSD,GBPUSD&from=2026-01-01&to=2026-12-01&weekday=wed`
//! `&session=london&bucket=hour&tz=Europe/London`.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use chrono::{NaiveDate, Weekday};
use oc_core::stats::{summarize, timezone, Bar, Summary, Tz};
use serde::{Deserialize, Serialize};

use crate::{
    archive::{split_id, Archive, Timeframe},
    auth::ApiError,
    AppState,
};

#[derive(Deserialize)]
pub struct RangeQuery {
    /// Comma-separated terminal ids: `EURUSD,binance:BTCUSDT`.
    pub symbols: String,
    /// First local date, inclusive: `2026-01-01`.
    pub from: String,
    /// Last local date, exclusive: `2026-12-01`.
    pub to: String,
    /// `mon` … `sun`, case-insensitive; absent means every day.
    #[serde(default)]
    pub weekday: Option<String>,
    pub session: String,
    #[serde(default = "hour")]
    pub bucket: String,
    #[serde(default = "utc")]
    pub tz: String,
}

fn hour() -> String {
    "hour".to_owned()
}

fn utc() -> String {
    "UTC".to_owned()
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// `YYYY-MM-DD`.
fn date(value: &str, which: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| bad(format!("`{which}` must be YYYY-MM-DD")))
}

fn weekday(value: &str) -> Result<Weekday, ApiError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" => Ok(Weekday::Mon),
        "tue" | "tuesday" => Ok(Weekday::Tue),
        "wed" | "wednesday" => Ok(Weekday::Wed),
        "thu" | "thursday" => Ok(Weekday::Thu),
        "fri" | "friday" => Ok(Weekday::Fri),
        "sat" | "saturday" => Ok(Weekday::Sat),
        "sun" | "sunday" => Ok(Weekday::Sun),
        other => Err(bad(format!("unknown weekday {other:?}"))),
    }
}

/// `10^-d`, never `10 ** -d` (which drifts in floating point).
fn scale(decimals: u32) -> f64 {
    10_f64.powi(-(decimals as i32))
}

/// One pip is ten ticks on a 3- or 5-decimal quote (FX convention), one tick
/// everywhere else.
fn pip_size(decimals: u32) -> f64 {
    if decimals >= 3 {
        10.0 * scale(decimals)
    } else {
        scale(decimals)
    }
}

#[derive(Serialize)]
pub struct Values {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
}

#[derive(Serialize)]
pub struct Extreme {
    pub date: String,
    pub price: f64,
    pub pips: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HourRow {
    pub hour: u32,
    pub days: usize,
    pub price: Values,
    pub pips: Values,
    pub min_day: Extreme,
    pub max_day: Extreme,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolReport {
    pub symbol: String,
    pub pip: f64,
    pub skipped: usize,
    pub hours: Vec<HourRow>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeReport {
    pub from: String,
    pub to: String,
    pub session: String,
    pub tz: String,
    pub symbols: Vec<SymbolReport>,
}

fn report(summary: Summary, pip: f64) -> Vec<HourRow> {
    summary
        .hours
        .into_iter()
        .map(|hour| HourRow {
            hour: hour.hour,
            days: hour.days,
            price: Values {
                min: hour.min,
                max: hour.max,
                mean: hour.mean,
                median: hour.median,
            },
            pips: Values {
                min: hour.min / pip,
                max: hour.max / pip,
                mean: hour.mean / pip,
                median: hour.median / pip,
            },
            min_day: Extreme {
                date: hour.min_day.date,
                price: hour.min_day.value,
                pips: hour.min_day.value / pip,
            },
            max_day: Extreme {
                date: hour.max_day.date,
                price: hour.max_day.value,
                pips: hour.max_day.value / pip,
            },
        })
        .collect()
}

pub async fn range(
    State(state): State<AppState>,
    Query(query): Query<RangeQuery>,
) -> Result<Json<RangeReport>, ApiError> {
    let from = date(&query.from, "from")?;
    let to = date(&query.to, "to")?;
    if to <= from {
        return Err(bad("`to` must be after `from`"));
    }
    if query.bucket != "hour" {
        return Err(bad("`bucket` must be hour"));
    }
    let weekday = query.weekday.as_deref().map(weekday).transpose()?;
    let tz: Tz = timezone(&query.tz).map_err(bad)?;
    let sessions = crate::sessions::load(&state.pool, &state.sessions_config()).await;
    let session = sessions
        .get(&query.session)
        .ok_or_else(|| bad(format!("unknown session {:?}", query.session)))?
        .clone();

    // One day either side of the UTC dates: every zone is within ±14 h.
    let read_from = from
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc()
        .timestamp()
        - 86_400;
    let read_to = to
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc()
        .timestamp()
        + 86_400;

    let symbols: Vec<String> = query
        .symbols
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    if symbols.is_empty() {
        return Err(bad("`symbols` is empty"));
    }

    let archive = Archive::new(state.pool.clone());
    let mut reports = Vec::new();
    for symbol in symbols {
        let Some((source, _native, id)) = state.interest().entry(&symbol) else {
            return Err(bad(format!("unknown symbol {symbol:?}")));
        };
        let decimals = state.interest().decimals(&symbol).unwrap_or(5);
        let (key_source, key) = split_id(&id);
        debug_assert_eq!(key_source, source.venue());
        let bars = archive
            .read(key_source, key, read_from, read_to, Timeframe::M1)
            .await
            .map_err(ApiError::internal)?;
        let tallies: Vec<Bar> = bars
            .into_iter()
            .map(|bar| Bar {
                time: bar.time,
                high: bar.high,
                low: bar.low,
            })
            .collect();
        let summary = summarize(&tallies, &session, from, to, weekday, tz);
        reports.push(SymbolReport {
            symbol,
            pip: pip_size(decimals),
            skipped: summary.skipped,
            hours: report(summary, pip_size(decimals)),
        });
    }

    Ok(Json(RangeReport {
        from: query.from,
        to: query.to,
        session: query.session,
        tz: query.tz,
        symbols: reports,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_five_decimal_quote_has_a_ten_tick_pip() {
        assert_eq!(pip_size(5), 0.0001);
        assert_eq!(pip_size(3), 0.01);
        assert_eq!(pip_size(2), 0.01);
        assert_eq!(pip_size(0), 1.0);
    }
}

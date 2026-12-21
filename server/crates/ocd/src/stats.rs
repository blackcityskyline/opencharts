//! `GET /api/stats/range` (38.4) and `POST /api/stats/query` (48.2).
//!
//! Reads M1 bars from the archive and hands them to `oc_core::stats`, which
//! owns the maths, the session windows and the filters. The range endpoint is
//! the older, fixed shape and runs through the same engine (`summarize`).
//!
//! Example body:
//! `{"symbols":["EURUSD"],"from":"2026-01-01","to":"2027-01-01","timezone":
//! "Europe/London","filters":{"weekdays":["wed"],"session":"london"},"metric":
//! "range","unit":"pips","group_by":"session_hour"}`

use std::collections::BTreeMap;

use axum::{
    extract::{rejection::JsonRejection, Query, State},
    http::StatusCode,
    Extension, Json,
};
use chrono::{NaiveDate, Weekday};
use oc_core::stats::{
    query as run_query, summarize, timezone, Aggregate, Bar, DayValue, GroupBy, Metric, Spec,
    SymbolBars, Tz, Unit,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    archive::{split_id, Archive, RawBar},
    auth::ApiError,
    AppState,
};

/// `[from, to)` over session hours when a session is set, else clock hours.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hours {
    pub from: u32,
    pub to: u32,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    /// `["mon", …]`; empty means every weekday.
    #[serde(default)]
    pub weekdays: Vec<String>,
    /// A configured session id; required by `group_by: "session_hour"`.
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub hours: Option<Hours>,
    /// `["2026-05-01", …]`, such as holidays or high-impact event days.
    #[serde(default)]
    pub exclude_days: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryBody {
    /// Terminal ids: `EURUSD`, `binance:BTCUSDT`.
    pub symbols: Vec<String>,
    /// First local date, inclusive.
    pub from: String,
    /// Last local date, exclusive.
    pub to: String,
    #[serde(default = "utc")]
    pub timezone: String,
    #[serde(default)]
    pub filters: Filters,
    /// A primitive metric name, or a named metric from `stats_describe`.
    pub metric: String,
    /// Absent takes the named metric's unit, or `price`.
    #[serde(default)]
    pub unit: Option<String>,
    pub group_by: String,
    /// Absent takes the named metric's aggregates, or the five defaults.
    #[serde(default)]
    pub aggregates: Option<Vec<String>>,
    #[serde(default)]
    pub with_days: bool,
    /// 69.3: set by the handler/dispatcher, never by the client body.
    #[serde(skip)]
    pub user_id: Option<i64>,
}

/// A statistics request may span at most ten years: `windows` and
/// `skipped_hours` walk each local date, so an open-ended range is a cheap way
/// to hold a worker thread for minutes.
const MAX_RANGE_DAYS: i64 = 3660;
const MAX_RANGE_ERROR: &str = "the range is wider than 10 years";

fn check_span(from: NaiveDate, to: NaiveDate) -> Result<(), ApiError> {
    if to <= from {
        return Err(bad("`to` must be after `from`"));
    }
    if (to - from).num_days() > MAX_RANGE_DAYS {
        return Err(bad(MAX_RANGE_ERROR));
    }
    Ok(())
}

fn utc() -> String {
    "UTC".to_owned()
}

fn price() -> String {
    "price".to_owned()
}

fn default_aggregates() -> Vec<String> {
    ["count", "min", "max", "mean", "median"]
        .map(str::to_owned)
        .to_vec()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    /// `"london:2"`, `"wed"`, `"2026-03"`, `"2026-03-04"` or a symbol id.
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour: Option<u32>,
    /// Days (date/symbol buckets) the aggregates are over.
    pub buckets: usize,
    pub aggregates: BTreeMap<String, f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_day: Option<DayValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_day: Option<DayValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryReport {
    pub from: String,
    pub to: String,
    pub timezone: String,
    pub metric: String,
    pub unit: String,
    pub group_by: String,
    /// `groups × columns`; at most 10 000.
    pub cells: usize,
    pub truncated: bool,
    pub skipped: usize,
    pub groups: Vec<GroupView>,
}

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

/// One symbol's stored M1 rows over `[from, to)`, plus its decimals.
async fn read_m1(
    state: &AppState,
    archive: &Archive,
    symbol: &str,
    from: i64,
    to: i64,
) -> Result<(u32, Vec<Bar>), ApiError> {
    let (decimals, raw) = read_raw(state, archive, symbol, &[(from, to)], false).await?;
    Ok((decimals, decode(&raw, decimals)))
}

/// The rows of the spans the spec can want, oldest span first. With
/// `with_previous`, each span also carries the stored bar just before it so
/// `true_range` has the previous chronological close across window gaps; the
/// context bars are de-duplicated against loaded spans before returning.
async fn read_raw(
    state: &AppState,
    archive: &Archive,
    symbol: &str,
    windows: &[(i64, i64)],
    with_previous: bool,
) -> Result<(u32, Vec<RawBar>), ApiError> {
    let Some((source, _native, id)) = state.interest().entry(symbol) else {
        return Err(bad(format!("unknown symbol {symbol:?}")));
    };
    let decimals = state.interest().decimals(symbol).unwrap_or(5);
    let (key_source, key) = split_id(&id);
    debug_assert_eq!(key_source, source.venue());
    let mut bars = Vec::new();
    for &(from, to) in windows {
        if with_previous {
            if let Some(previous) = archive
                .read_tick_before(key_source, key, from)
                .await
                .map_err(ApiError::internal)?
            {
                bars.push(previous);
            }
        }
        bars.extend(
            archive
                .read_ticks(key_source, key, from, to)
                .await
                .map_err(ApiError::internal)?,
        );
    }
    if with_previous {
        bars.sort_by_key(|bar| bar.ts);
        bars.dedup_by_key(|bar| bar.ts);
    }
    Ok((decimals, bars))
}

/// Integer ticks → the floats the engine computes with, once per row.
fn decode(raw: &[RawBar], decimals: u32) -> Vec<Bar> {
    let scale = 10_f64.powi(decimals as i32);
    raw.iter()
        .map(|bar| Bar {
            time: bar.ts,
            open: bar.open as f64 / scale,
            high: bar.high as f64 / scale,
            low: bar.low as f64 / scale,
            close: bar.close as f64 / scale,
            volume: bar.volume,
        })
        .collect()
}

/// One day either side of the UTC dates: every zone is within ±14 h.
fn read_window(from: NaiveDate, to: NaiveDate) -> (i64, i64) {
    let midnight = |date: NaiveDate| {
        date.and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc()
            .timestamp()
    };
    (midnight(from) - 86_400, midnight(to) + 86_400)
}

fn parse<T: serde::de::DeserializeOwned>(
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<T, ApiError> {
    let Json(value) = payload.map_err(|rejection| bad(rejection.body_text()))?;
    serde_json::from_value(value).map_err(|error| bad(error.to_string()))
}

/// `POST /api/stats/query`.
pub async fn query(
    State(state): State<AppState>,
    auth: Option<Extension<crate::auth::AuthInfo>>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Json<QueryReport>, ApiError> {
    let mut body: QueryBody = parse(payload)?;
    body.user_id =
        Some(crate::auth::acting_user(&state, auth.as_ref().map(|Extension(info)| info)).await?);
    let report = state
        .within_query_budget(async { run(&state, body).await })
        .await?;
    Ok(Json(report))
}

/// Validate a body and build the engine's spec. `stats_saved` uses it too, so a
/// stored query is refused by the same parser that would run it.
pub(crate) async fn spec_of(state: &AppState, body: &QueryBody) -> Result<Spec, ApiError> {
    let from = date(&body.from, "from")?;
    let to = date(&body.to, "to")?;
    check_span(from, to)?;
    if body.symbols.is_empty() {
        return Err(bad("`symbols` is empty"));
    }
    // A stored query is checked against the same universe a direct one reads
    // (51.4), so a typo is refused at save time, not only at run time.
    {
        let interest = state.interest();
        for symbol in &body.symbols {
            if interest.entry(symbol).is_none() {
                return Err(bad(format!("unknown symbol {symbol:?}")));
            }
        }
    }
    let tz: Tz = timezone(&body.timezone).map_err(bad)?;
    // A named metric is data: its measure goes through the same parsers a
    // hand-written query uses. An explicit `unit`/`aggregates` still wins.
    let named =
        crate::stats_registry::named_metric(state.reader(), body.user_id, &body.metric).await?;
    let metric_name = named
        .as_ref()
        .map(|row| row.metric.clone())
        .unwrap_or_else(|| body.metric.clone());
    let unit_name = body
        .unit
        .clone()
        .or_else(|| named.as_ref().map(|row| row.unit.clone()))
        .unwrap_or_else(price);
    let aggregates_names = body
        .aggregates
        .clone()
        .or_else(|| named.as_ref().map(|row| row.aggregates.clone()))
        .unwrap_or_else(default_aggregates);
    let metric = Metric::parse(&metric_name).map_err(bad)?;
    let unit = Unit::parse(&unit_name).map_err(bad)?;
    let group_by = GroupBy::parse(&body.group_by).map_err(bad)?;
    let aggregates = aggregates_names
        .iter()
        .map(|name| Aggregate::parse(name).map_err(bad))
        .collect::<Result<Vec<_>, _>>()?;
    let weekdays = if body.filters.weekdays.is_empty() {
        None
    } else {
        Some(
            body.filters
                .weekdays
                .iter()
                .map(|name| weekday(name))
                .collect::<Result<Vec<_>, _>>()?,
        )
    };
    let exclude_days = body
        .filters
        .exclude_days
        .iter()
        .map(|value| date(value, "exclude_days"))
        .collect::<Result<Vec<_>, _>>()?;
    let hours = match &body.filters.hours {
        Some(hours) => {
            if hours.from >= hours.to {
                return Err(bad("`hours.from` must be less than `hours.to`"));
            }
            Some((hours.from, hours.to))
        }
        None => None,
    };
    let session = match &body.filters.session {
        Some(id) => {
            let sessions = crate::sessions::load(&state.pool, &state.sessions_config()).await;
            Some(
                sessions
                    .get(id)
                    .ok_or_else(|| bad(format!("unknown session {id:?}")))?
                    .clone(),
            )
        }
        None => None,
    };
    if group_by == GroupBy::SessionHour && session.is_none() {
        return Err(bad("`group_by` session_hour needs `filters.session`"));
    }

    Ok(Spec {
        from,
        to,
        tz,
        session,
        weekdays,
        hours,
        exclude_days,
        metric,
        unit,
        group_by,
        aggregates,
        with_days: body.with_days,
    })
}

/// The query itself, shared with the MCP `stats_query` tool (48.3), so both
/// surfaces validate and compute through one function.
pub(crate) async fn run(state: &AppState, body: QueryBody) -> Result<QueryReport, ApiError> {
    let spec = spec_of(state, &body).await?;

    #[cfg(test)]
    hold_a_read_connection(state).await?;

    // Only the spans the filters can want: a year of Wednesdays is 52 local
    // days, not 365 (49.2). The per-bar filter still decides.
    let windows = oc_core::stats::windows(&spec);

    let fetch_started = std::time::Instant::now();
    let archive = Archive::new(state.reader().clone());
    let mut raw = Vec::new();
    let mut rows = 0;
    for symbol in &body.symbols {
        let (decimals, bars) = read_raw(state, &archive, symbol, &windows, true).await?;
        rows += bars.len();
        raw.push((symbol.clone(), decimals, bars));
    }
    let fetch_ms = fetch_started.elapsed().as_millis();

    let decode_started = std::time::Instant::now();
    let symbols: Vec<SymbolBars> = raw
        .into_iter()
        .map(|(symbol, decimals, bars)| SymbolBars {
            symbol,
            decimals,
            bars: decode(&bars, decimals),
        })
        .collect();
    let decode_ms = decode_started.elapsed().as_millis();

    let compute_started = std::time::Instant::now();
    let report = run_query(&symbols, &spec).map_err(bad)?;
    tracing::debug!(
        rows,
        windows = windows.len(),
        fetch_ms,
        decode_ms,
        compute_ms = compute_started.elapsed().as_millis(),
        "stats query"
    );

    Ok(QueryReport {
        from: body.from,
        to: body.to,
        timezone: body.timezone,
        metric: body.metric,
        unit: spec.unit.name().to_owned(),
        group_by: spec.group_by.name().to_owned(),
        cells: report.cells,
        truncated: report.truncated,
        skipped: report.skipped,
        groups: report
            .groups
            .into_iter()
            .map(|row| GroupView {
                key: row.key,
                hour: row.hour,
                buckets: row.buckets,
                aggregates: row
                    .aggregates
                    .into_iter()
                    .map(|(kind, value)| (kind.name().to_owned(), value))
                    .collect(),
                min_day: row.min_day,
                max_day: row.max_day,
            })
            .collect(),
    })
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

fn report(summary: oc_core::stats::Summary, pip: f64) -> Vec<HourRow> {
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
    state
        .within_query_budget(async { range_report(&state, query).await })
        .await
        .map(Json)
}

async fn range_report(state: &AppState, query: RangeQuery) -> Result<RangeReport, ApiError> {
    let from = date(&query.from, "from")?;
    let to = date(&query.to, "to")?;
    check_span(from, to)?;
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

    let (read_from, read_to) = read_window(from, to);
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

    let archive = Archive::new(state.reader().clone());
    let mut reports = Vec::new();
    for symbol in symbols {
        let (decimals, bars) = read_m1(state, &archive, &symbol, read_from, read_to).await?;
        let summary = summarize(&bars, &session, from, to, weekday, tz);
        reports.push(SymbolReport {
            symbol,
            pip: pip_size(decimals),
            skipped: summary.skipped,
            hours: report(summary, pip_size(decimals)),
        });
    }

    Ok(RangeReport {
        from: query.from,
        to: query.to,
        session: query.session,
        tz: query.tz,
        symbols: reports,
    })
}

/// Test hook for 49.1: take a read connection and sleep, so the query budget
/// really does drop a checked-out connection instead of an idle future.
#[cfg(test)]
async fn hold_a_read_connection(state: &AppState) -> Result<(), ApiError> {
    let delay = state
        .test_read_delay_ms
        .load(std::sync::atomic::Ordering::Relaxed);
    if delay == 0 {
        return Ok(());
    }
    let mut connection = state.reader().acquire().await.map_err(ApiError::internal)?;
    sqlx::query("SELECT 1")
        .execute(&mut *connection)
        .await
        .map_err(ApiError::internal)?;
    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oanda::Instrument;
    use crate::source::SourceId;
    use std::sync::atomic::Ordering;

    fn body() -> Result<Json<Value>, JsonRejection> {
        Ok(Json(serde_json::json!({
            "symbols": ["EURUSD"],
            "from": "2026-01-01",
            "to": "2026-02-01",
            "metric": "range",
            "group_by": "session_hour",
            "filters": { "weekdays": ["wed"], "session": "london" }
        })))
    }

    #[tokio::test]
    async fn the_budget_answers_503_and_frees_the_connection() {
        let pool = crate::db::open_memory().await.expect("db");
        let state = AppState::new(pool.clone(), "secret")
            .with_reader(pool)
            .with_query_timeout(std::time::Duration::from_millis(50));
        state.interest().set_source_instruments(
            SourceId::Oanda,
            &[Instrument {
                market_hours: None,
                name: "EUR_USD".to_owned(),
                kind: "CURRENCY".to_owned(),
                display_name: "EUR/USD".to_owned(),
                display_precision: 5,
                quote_currency: String::new(),
                margin_rate: 0.02,
            }],
        );
        state.test_read_delay_ms.store(500, Ordering::Relaxed);
        match query(State(state.clone()), None, body()).await {
            Ok(_) => panic!("the slow read must answer 503"),
            Err(error) => {
                let (code, message, status) = error.parts();
                assert_eq!(code, "query_too_slow");
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(message, "the query took longer than 0 s; narrow the range");
            }
        }

        // The connection the dropped future held is back in the pool. Give
        // the recovery query a normal budget so a loaded runner cannot turn
        // the 50 ms timeout into a second, unrelated failure.
        state.test_read_delay_ms.store(0, Ordering::Relaxed);
        let recovered = state
            .clone()
            .with_query_timeout(std::time::Duration::from_secs(5));
        assert!(
            query(State(recovered), None, body()).await.is_ok(),
            "fast read"
        );
    }

    #[test]
    fn a_five_decimal_quote_has_a_ten_tick_pip() {
        assert_eq!(pip_size(5), 0.0001);
        assert_eq!(pip_size(3), 0.01);
        assert_eq!(pip_size(2), 0.01);
        assert_eq!(pip_size(0), 1.0);
    }
}

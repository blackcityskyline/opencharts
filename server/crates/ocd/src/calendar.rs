//! The economic calendar (docs/ROADMAP.md → 46.1).
//!
//! Two public weekly feeds from Fair Economy carry the week's events; the
//! month pages (46.2) carry the `actual` values. Both are parsed into one row
//! shape: UTC seconds, the site's own word when a time is not a clock, and a
//! stable id so an upsert never duplicates an event.
//!
//! Politeness lives here, not in callers: one request at a time, a
//! descriptive `User-Agent`, the same feed never twice inside a minute, and a
//! 429/403 stops the job for an hour.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    extract::{Query, State},
    Extension, Json,
};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex;

use crate::{auth::ApiError, now_seconds, AppState};

pub const THIS_WEEK: &str = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";
pub const NEXT_WEEK: &str = "https://nfs.faireconomy.media/ff_calendar_nextweek.json";
pub const MONTH_URL: &str = "https://www.forexfactory.com/calendar?month=";
pub const AGENT: &str = "opencharts-calendar/0.1 (+self-hosted terminal; one request at a time)";
/// The same feed is never read twice inside this many seconds.
pub const MIN_GAP_SECS: i64 = 60;
/// A 429 or 403 stops the calendar job for an hour.
pub const BACKOFF_SECS: i64 = 60 * 60;
/// `GET /api/calendar` refuses a wider span.
pub const MAX_SPAN_SECS: i64 = 31 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub ts: i64,
    pub ts_kind: String,
    pub currency: String,
    pub title: String,
    pub impact: String,
    pub forecast: String,
    pub previous: String,
    pub actual: String,
    pub source: String,
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(axum::http::StatusCode::BAD_REQUEST, "bad_request", message)
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn impact_of(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "holiday" => Some("holiday"),
        _ => None,
    }
}

/// `ts|currency|title` hashed, so a re-published feed updates its own row.
pub fn event_id(ts: i64, currency: &str, title: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(ts.to_string().as_bytes());
    digest.update(b"|");
    digest.update(currency.as_bytes());
    digest.update(b"|");
    digest.update(title.as_bytes());
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn parse_date(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|at| at.timestamp())
}

fn event(ts: i64, currency: &str, title: &str, impact: &str, source: &str) -> CalendarEvent {
    CalendarEvent {
        id: event_id(ts, currency, title),
        ts,
        ts_kind: "time".to_owned(),
        currency: currency.to_owned(),
        title: title.to_owned(),
        impact: impact.to_owned(),
        forecast: String::new(),
        previous: String::new(),
        actual: String::new(),
        source: source.to_owned(),
    }
}

/// The weekly feed: `[{title, country, date, impact, forecast, previous}]`.
/// `country` is the currency, or `All` for events that concern every market.
pub fn parse_feed(body: &str) -> Result<Vec<CalendarEvent>, String> {
    let rows: Vec<Value> = serde_json::from_str(body)
        .map_err(|_| "the calendar feed answered with something that is not JSON".to_owned())?;
    let mut events = Vec::new();
    for row in &rows {
        let title = text(row.get("title"));
        let currency = text(row.get("country"));
        let at = parse_date(&text(row.get("date")));
        let impact = impact_of(&text(row.get("impact")));
        let (Some(at), Some(impact)) = (at, impact) else {
            continue;
        };
        if title.is_empty() || currency.is_empty() {
            continue;
        }
        let mut parsed = event(at, &currency, &title, impact, "week");
        parsed.forecast = text(row.get("forecast"));
        parsed.previous = text(row.get("previous"));
        events.push(parsed);
    }
    if events.is_empty() && !rows.is_empty() {
        return Err(
            "the calendar feed has an unexpected shape: no entry has a title, currency, date and impact"
                .to_owned(),
        );
    }
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.title.cmp(&b.title)));
    Ok(events)
}

/// The site's own word for a time that is not a clock. The month page marks
/// these with `timeMasked`; `All Day` is a whole-day event, anything else
/// (`Tentative`, `Day 1`, `Oct data`) is tentative.
pub fn masked_kind(label: &str) -> &'static str {
    if label.to_ascii_lowercase().contains("all day") {
        "all_day"
    } else {
        "tentative"
    }
}

/// Upsert; a non-empty `actual` is never replaced by an empty one (the weekly
/// feed has no `actual` at all, and must not erase what a month page found).
pub async fn upsert(pool: &SqlitePool, events: &[CalendarEvent]) -> Result<u64, sqlx::Error> {
    let now = now_seconds();
    let mut count = 0;
    for event in events {
        sqlx::query(
            "INSERT INTO calendar_events \
                (id, ts, ts_kind, currency, title, impact, forecast, previous, actual, source, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
                ts = excluded.ts, ts_kind = excluded.ts_kind, currency = excluded.currency, \
                title = excluded.title, impact = excluded.impact, \
                forecast = excluded.forecast, previous = excluded.previous, \
                actual = CASE \
                    WHEN calendar_events.actual <> '' AND excluded.actual = '' \
                    THEN calendar_events.actual ELSE excluded.actual END, \
                source = excluded.source, updated_at = excluded.updated_at",
        )
        .bind(&event.id)
        .bind(event.ts)
        .bind(&event.ts_kind)
        .bind(&event.currency)
        .bind(&event.title)
        .bind(&event.impact)
        .bind(&event.forecast)
        .bind(&event.previous)
        .bind(&event.actual)
        .bind(&event.source)
        .bind(now)
        .execute(pool)
        .await?;
        count += 1;
    }
    Ok(count)
}

/// `GET /api/calendar` rows in time order.
pub async fn query(
    pool: &SqlitePool,
    from: i64,
    to: i64,
    currencies: &[String],
    impacts: &[String],
) -> Result<Vec<CalendarEvent>, sqlx::Error> {
    let mut sql =
        "SELECT id, ts, ts_kind, currency, title, impact, forecast, previous, actual, source \
                   FROM calendar_events WHERE ts >= ? AND ts < ?"
            .to_owned();
    if !currencies.is_empty() {
        sql.push_str(&format!(
            " AND currency IN ({})",
            vec!["?"; currencies.len()].join(", ")
        ));
    }
    if !impacts.is_empty() {
        sql.push_str(&format!(
            " AND impact IN ({})",
            vec!["?"; impacts.len()].join(", ")
        ));
    }
    sql.push_str(" ORDER BY ts ASC, title ASC");

    let mut request = sqlx::query(&sql).bind(from).bind(to);
    for currency in currencies {
        request = request.bind(currency);
    }
    for impact in impacts {
        request = request.bind(impact);
    }
    let rows = request.fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| CalendarEvent {
            id: row.get("id"),
            ts: row.get("ts"),
            ts_kind: row.get("ts_kind"),
            currency: row.get("currency"),
            title: row.get("title"),
            impact: row.get("impact"),
            forecast: row.get("forecast"),
            previous: row.get("previous"),
            actual: row.get("actual"),
            source: row.get("source"),
        })
        .collect())
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub currencies: Option<String>,
    #[serde(default)]
    pub impact: Option<String>,
}

fn csv(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.to_ascii_uppercase())
        .collect()
}

/// `GET /api/calendar?from=&to=&currencies=&impact=`, UTC seconds, at most 31
/// days per call.
pub async fn list(
    State(state): State<AppState>,
    _auth: Option<Extension<crate::auth::AuthInfo>>,
    Query(params): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    if params.from >= params.to {
        return Err(bad("`from` must be before `to`"));
    }
    if params.to - params.from > MAX_SPAN_SECS {
        return Err(bad("the calendar span is at most 31 days"));
    }
    let currencies = csv(params.currencies.as_deref());
    let mut impacts: Vec<String> = params
        .impact
        .as_deref()
        .map(|value| {
            csv(Some(value))
                .into_iter()
                .map(|entry| entry.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    for impact in &impacts {
        if !matches!(impact.as_str(), "low" | "medium" | "high" | "holiday") {
            return Err(bad(format!(
                "`impact` must be low, medium, high or holiday, not {impact:?}"
            )));
        }
    }
    impacts.sort();
    impacts.dedup();
    let events = query(
        state.reader(),
        params.from,
        params.to,
        &currencies,
        &impacts,
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({ "events": events })))
}

type FetchFuture = Pin<Box<dyn Future<Output = Result<(u16, String), String>> + Send>>;
pub type Fetcher = Arc<dyn Fn(String) -> FetchFuture + Send + Sync>;

fn default_fetcher(route: &crate::net::Route) -> Fetcher {
    // The calendar belongs to no source: the global default routes it (66.2).
    let client = route.http_as(crate::net::ClientKind::Rest, Some(AGENT));
    Arc::new(move |url| {
        let client = client.clone();
        Box::pin(async move {
            let response = client
                .get(&url)
                .header("accept", "application/json, text/html;q=0.8")
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let status = response.status().as_u16();
            let body = response.text().await.map_err(|error| error.to_string())?;
            Ok((status, body))
        })
    })
}

pub struct CalendarService {
    fetch: Fetcher,
    last: Mutex<HashMap<String, i64>>,
    backoff_until: AtomicI64,
    /// `(event id, poll minute)` already attempted; a restart may repeat one.
    attempts: Mutex<std::collections::HashSet<(String, i64)>>,
}

impl CalendarService {
    pub fn new(route: &crate::net::Route) -> Self {
        Self::with_fetcher(default_fetcher(route))
    }

    pub fn with_fetcher(fetch: Fetcher) -> Self {
        Self {
            fetch,
            last: Mutex::new(HashMap::new()),
            backoff_until: AtomicI64::new(0),
            attempts: Mutex::new(std::collections::HashSet::new()),
        }
    }

    /// False inside the minute after the same URL was read.
    pub async fn claim(&self, url: &str, now: i64) -> bool {
        let mut last = self.last.lock().await;
        if last.get(url).is_some_and(|at| now - at < MIN_GAP_SECS) {
            return false;
        }
        last.insert(url.to_owned(), now);
        true
    }

    fn backing_off(&self, now: i64) -> bool {
        self.backoff_until.load(Ordering::Relaxed) > now
    }

    pub async fn refresh_week(&self, pool: &SqlitePool) -> Result<usize, String> {
        let now = now_seconds();
        if self.backing_off(now) {
            return Err("the calendar is backing off after a 429/403".to_owned());
        }
        let mut written = 0;
        for url in [THIS_WEEK, NEXT_WEEK] {
            if !self.claim(url, now).await {
                continue;
            }
            let (status, body) = (self.fetch)(url.to_owned()).await?;
            if status == 404 {
                // `nextweek` is not published yet; that is not a failure.
                continue;
            }
            if status == 429 || status == 403 {
                self.backoff_until
                    .store(now + BACKOFF_SECS, Ordering::Relaxed);
                return Err(format!(
                    "the calendar feed answered {status}; the job stops for an hour"
                ));
            }
            if status != 200 {
                return Err(format!("the calendar feed answered HTTP {status}"));
            }
            let events = parse_feed(&body)?;
            written += upsert(pool, &events)
                .await
                .map_err(|error| error.to_string())? as usize;
        }
        Ok(written)
    }
}

impl Default for CalendarService {
    fn default() -> Self {
        Self::new(&crate::net::Route::direct())
    }
}

/// `OCD_CALENDAR=on|off`; on by default.
pub async fn supervise(state: AppState, every: Duration) {
    let service = CalendarService::new(&crate::net::route(&state, None).await);
    loop {
        match service.refresh_week(&state.pool).await {
            Ok(count) => tracing::debug!("calendar feed wrote {count} rows"),
            Err(error) => tracing::warn!("calendar feed: {error}"),
        }
        tokio::time::sleep(every).await;
    }
}

// ── Month pages (46.2) ──────────────────────────────────────────────────
//
// One page is a month of events, ~1.6 MB. The page keeps them in a JSON array
// (`calendarComponentStates[1] = { days: [...] }`), each event carrying the
// `actual` value the weekly feeds never publish. Only the `dateline` (UTC
// seconds) is used for the time; `timeLabel` is in the reader's zone.

/// `dec.2026`, the spelling the site's own month links use.
pub fn month_url(month: u32, year: i32) -> String {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let name = NAMES[(month.clamp(1, 12) - 1) as usize];
    format!("{MONTH_URL}{name}.{year}")
}

fn month_of(ts: i64) -> (i32, u32) {
    let at = DateTime::from_timestamp(ts, 0).unwrap_or_default();
    use chrono::Datelike;
    (at.year(), at.month())
}

/// The index just past the array that starts at `start`, balancing brackets
/// outside strings.
fn array_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == b'[' {
            depth += 1;
        } else if byte == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
        index += 1;
    }
    None
}

/// The month page's events. A bot check or a site change is an error, never a
/// silent empty month.
pub fn parse_month_page(html: &str) -> Result<Vec<CalendarEvent>, String> {
    const STATE: &str = "calendarComponentStates[1] = {";
    let state = html.find(STATE).ok_or_else(|| {
        "the page has no calendar data (a bot check, or the site changed)".to_owned()
    })?;
    let days = html[state..]
        .find("days: [")
        .map(|offset| state + offset + "days: [".len() - 1)
        .ok_or_else(|| "the page has no calendar days".to_owned())?;
    let end =
        array_end(html, days).ok_or_else(|| "the calendar days array never ends".to_owned())?;
    let list: Vec<Value> = serde_json::from_str(&html[days..end])
        .map_err(|_| "the calendar days array is not JSON".to_owned())?;

    let mut events = Vec::new();
    for day in &list {
        let Some(rows) = day.get("events").and_then(Value::as_array) else {
            continue;
        };
        for row in rows {
            let title = text(row.get("name"));
            let currency = text(row.get("currency"));
            let at = row.get("dateline").and_then(Value::as_i64);
            let impact = impact_of(&text(row.get("impactName")));
            let (Some(at), Some(impact)) = (at, impact) else {
                continue;
            };
            if title.is_empty() || currency.is_empty() {
                continue;
            }
            let masked = row.get("timeMasked").and_then(Value::as_bool) == Some(true);
            let label = text(row.get("timeLabel"));
            let mut event = event(at, &currency, &title, impact, "month");
            event.ts_kind = if masked {
                masked_kind(&label).to_owned()
            } else {
                "time".to_owned()
            };
            event.forecast = text(row.get("forecast"));
            event.previous = text(row.get("previous"));
            event.actual = text(row.get("actual"));
            events.push(event);
        }
    }
    if events.is_empty() {
        return Err("the page's calendar has no events".to_owned());
    }
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.title.cmp(&b.title)));
    Ok(events)
}

/// How long after an event its month page is read, in minutes.
pub const ACTUAL_POLLS_MINUTES: [i64; 4] = [1, 3, 10, 30];

impl CalendarService {
    /// One month page at most per minute, and only while a passed event still
    /// has no `actual`. Returns how many rows the page wrote.
    pub async fn poll_actuals(&self, pool: &SqlitePool) -> Result<usize, String> {
        self.poll_actuals_at(pool, now_seconds()).await
    }

    pub async fn poll_actuals_at(&self, pool: &SqlitePool, now: i64) -> Result<usize, String> {
        if self.backing_off(now) {
            return Ok(0);
        }
        // At most one page read per minute overall.
        {
            let last = self.last.lock().await;
            if last.get("month").is_some_and(|at| now - at < MIN_GAP_SECS) {
                return Ok(0);
            }
        }
        let rows = sqlx::query_as::<_, (String, i64)>(
            "SELECT id, ts FROM calendar_events \
             WHERE actual = '' AND ts <= ? AND ts >= ? ORDER BY ts ASC LIMIT 200",
        )
        .bind(now - 60)
        .bind(now - 24 * 60 * 60)
        .fetch_all(pool)
        .await
        .map_err(|error| error.to_string())?;

        let mut due: Vec<(i64, String, (i32, u32))> = Vec::new();
        {
            let attempts = self.attempts.lock().await;
            for (id, ts) in rows {
                let elapsed = (now - ts) / 60;
                let target = ACTUAL_POLLS_MINUTES
                    .iter()
                    .rev()
                    .copied()
                    .find(|minute| *minute <= elapsed);
                let Some(target) = target else { continue };
                if attempts.contains(&(id.clone(), target)) {
                    continue;
                }
                due.push((ts, id, month_of(ts)));
            }
        }
        if due.is_empty() {
            return Ok(0);
        }
        // Read the newest month first; events cluster there.
        due.sort_by_key(|event| std::cmp::Reverse(event.0));
        let (_, _, (year, month)) = due[0];
        self.last.lock().await.insert("month".to_owned(), now);
        let url = month_url(month, year);
        let (status, body) = (self.fetch)(url).await?;
        if status == 429 || status == 403 {
            self.backoff_until
                .store(now + BACKOFF_SECS, Ordering::Relaxed);
            return Err(format!(
                "the month page answered {status}; the job stops for an hour"
            ));
        }
        if status != 200 {
            return Err(format!("the month page answered HTTP {status}"));
        }
        let events = parse_month_page(&body)?;
        let written = upsert(pool, &events)
            .await
            .map_err(|error| error.to_string())?;
        // Only this month was read; the other due events keep their schedule.
        let mut attempts = self.attempts.lock().await;
        for (ts, id, _) in &due {
            if month_of(*ts) == (year, month) {
                let elapsed = (now - ts) / 60;
                if let Some(target) = ACTUAL_POLLS_MINUTES
                    .iter()
                    .rev()
                    .copied()
                    .find(|minute| *minute <= elapsed)
                {
                    attempts.insert((id.clone(), target));
                }
            }
        }
        Ok(written as usize)
    }
}

/// Polls actual values every 30 s; four reads per event, at most one page per
/// minute. The weekly feed keeps its own 30-minute supervisor.
pub async fn supervise_actuals(state: AppState, every: Duration) {
    let service = CalendarService::new(&crate::net::route(&state, None).await);
    loop {
        match service.poll_actuals(&state.pool).await {
            Ok(0) => {}
            Ok(count) => tracing::debug!("calendar actuals updated {count} rows"),
            Err(error) => tracing::warn!("calendar actuals: {error}"),
        }
        tokio::time::sleep(every).await;
    }
}

// ── History backfill (46.3) ─────────────────────────────────────────────
//
// A one-off command, not a job: one month page every 10 s, each finished month
// remembered so a rerun resumes. Any 429/403 stops the whole run: the site's
// terms forbid scraping, and this is for the owner's own database only.

/// `2020-01` → `(2020, 1)`; `now` means the current UTC month.
pub fn parse_month_arg(text: &str) -> Result<(i32, u32), String> {
    if text.trim().eq_ignore_ascii_case("now") {
        return Ok(month_of(now_seconds()));
    }
    let (year, month) = text
        .trim()
        .split_once('-')
        .ok_or_else(|| format!("`{text}` is not `YYYY-MM`"))?;
    let year: i32 = year.parse().map_err(|_| format!("`{text}` has no year"))?;
    let month: u32 = month
        .parse()
        .map_err(|_| format!("`{text}` has no month"))?;
    if !(1..=12).contains(&month) || !(1970..=9999).contains(&year) {
        return Err(format!("`{text}` is not a real month"));
    }
    Ok((year, month))
}

#[derive(Debug)]
pub struct BackfillReport {
    pub months: usize,
    pub rows: usize,
    pub already_done: usize,
}

/// Months from `from` to `to` inclusive, oldest first.
fn months_between(from: (i32, u32), to: (i32, u32)) -> Vec<(i32, u32)> {
    let first = from.0 * 12 + from.1 as i32 - 1;
    let last = to.0 * 12 + to.1 as i32 - 1;
    (first..=last)
        .map(|index| (index.div_euclid(12), (index.rem_euclid(12) + 1) as u32))
        .collect()
}

fn month_key(year: i32, month: u32) -> String {
    format!("{year:04}-{month:02}")
}

async fn month_done(pool: &SqlitePool, key: &str) -> Result<bool, String> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT rows FROM calendar_months WHERE month = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .map_err(|error| error.to_string())?;
    Ok(row.is_some())
}

async fn mark_month(pool: &SqlitePool, key: &str, rows: usize) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO calendar_months (month, done_at, rows) VALUES (?, ?, ?) \
         ON CONFLICT(month) DO UPDATE SET done_at = excluded.done_at, rows = excluded.rows",
    )
    .bind(key)
    .bind(now_seconds())
    .bind(rows as i64)
    .execute(pool)
    .await
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// Reads every missing month once, `pause` between requests.
pub async fn backfill(
    pool: &SqlitePool,
    service: &CalendarService,
    from: (i32, u32),
    to: (i32, u32),
    pause: Duration,
) -> Result<BackfillReport, String> {
    let months = months_between(from, to);
    let mut report = BackfillReport {
        months: 0,
        rows: 0,
        already_done: 0,
    };
    let total = months.len();
    for (index, (year, month)) in months.into_iter().enumerate() {
        let key = month_key(year, month);
        if month_done(pool, &key).await? {
            report.already_done += 1;
            continue;
        }
        let (status, body) = (service.fetch)(month_url(month, year)).await?;
        if status == 429 || status == 403 {
            return Err(format!(
                "{key}: the site answered {status}; the backfill stops here (run it again tomorrow to resume)"
            ));
        }
        if status != 200 {
            return Err(format!("{key}: the month page answered HTTP {status}"));
        }
        let events = parse_month_page(&body).map_err(|error| format!("{key}: {error}"))?;
        let rows = upsert(pool, &events)
            .await
            .map_err(|error| format!("{key}: {error}"))?;
        mark_month(pool, &key, rows as usize).await?;
        report.months += 1;
        report.rows += rows as usize;
        tracing::info!("{key}: {rows} rows");
        if index + 1 < total && !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
    }
    Ok(report)
}

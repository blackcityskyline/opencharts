//! M1 candle archive and its read side (docs/ROADMAP.md → 38.2).
//!
//! M1 is the only stored granularity. Larger timeframes are folded at read
//! time, so adding H4 or D1 needs no backfill. Bucket edges are UTC epoch
//! multiples: every supported timeframe divides a day, and epoch zero is a
//! Thursday 00:00, so a D1 bucket starts at 00:00 UTC in every zone.
//!
//! Prices are integer ticks at the instrument's `tick_size`, stored with the
//! decimal count implied by that string (`0.01` → 2). A price is turned back
//! into a float by one division by 10^d, which is the same double the source's
//! decimal string parses to.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::{
    auth::ApiError,
    config::Config,
    oanda::CandleRequest,
    pricing::BoxFuture,
    source::{SourceId, VenueSymbol},
    AppState,
};

/// Query range cap: the endpoint serves charts, not exports (38.4 reads the
/// rows directly for whole-year statistics).
const MAX_RANGE_SECONDS: i64 = 31 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timeframe {
    M1,
    M5,
    M15,
    M30,
    H1,
    H4,
    D1,
}

impl Timeframe {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "M1" => Some(Timeframe::M1),
            "M5" => Some(Timeframe::M5),
            "M15" => Some(Timeframe::M15),
            "M30" => Some(Timeframe::M30),
            "H1" => Some(Timeframe::H1),
            "H4" => Some(Timeframe::H4),
            "D1" => Some(Timeframe::D1),
            _ => None,
        }
    }

    pub fn seconds(self) -> i64 {
        match self {
            Timeframe::M1 => 60,
            Timeframe::M5 => 300,
            Timeframe::M15 => 900,
            Timeframe::M30 => 1800,
            Timeframe::H1 => 3600,
            Timeframe::H4 => 4 * 3600,
            Timeframe::D1 => 24 * 3600,
        }
    }
}

/// One bar as a source reports it, at any granularity.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Candle {
    pub time: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

/// A bar that has been turned into ticks but not stored yet.
#[derive(Debug, Clone, PartialEq)]
pub struct TickedCandle {
    pub time: i64,
    open: i64,
    high: i64,
    low: i64,
    close: i64,
    pub volume: f64,
}

/// Decimal places implied by a tick size string: `0.01` → 2, `0.01000000` → 2.
fn decimals(tick_size: &str) -> u32 {
    if let Some(exponent) = tick_size
        .split_once(['e', 'E'])
        .and_then(|(_, tail)| tail.parse::<i32>().ok())
    {
        // Scientific notation (`1e-4`), the form a JS client may send.
        return if exponent < 0 { (-exponent) as u32 } else { 0 };
    }
    let Some((_, fraction)) = tick_size.split_once('.') else {
        // `1`, `5`: whole-number ticks.
        return 0;
    };
    fraction.trim_end_matches('0').len() as u32
}

fn tick_scale(decimals: u32) -> f64 {
    10_f64.powi(decimals as i32)
}

impl TickedCandle {
    pub fn new(candle: &Candle, tick_size: &str) -> Self {
        let scale = tick_scale(decimals(tick_size));
        let to_ticks = |value: f64| (value * scale).round() as i64;
        TickedCandle {
            time: candle.time,
            open: to_ticks(candle.open),
            high: to_ticks(candle.high),
            low: to_ticks(candle.low),
            close: to_ticks(candle.close),
            volume: candle.volume,
        }
    }

    fn to_candle(&self, tick_size: &str) -> Candle {
        let scale = tick_scale(decimals(tick_size));
        let price = |ticks: i64| ticks as f64 / scale;
        Candle {
            time: self.time,
            open: price(self.open),
            high: price(self.high),
            low: price(self.low),
            close: price(self.close),
            volume: self.volume,
        }
    }
}

/// `binance:BTCUSDT` → ("binance", "BTCUSDT"); a bare id is its own symbol.
pub fn split_id(id: &str) -> (&str, &str) {
    match id.split_once(':') {
        Some((source, symbol)) => (source, symbol),
        // A bare id is OANDA, exactly as `VenueSymbol::parse` reads it.
        None => ("oanda", id),
    }
}

pub struct Archive {
    pool: SqlitePool,
}

impl Archive {
    pub fn new(pool: SqlitePool) -> Self {
        Archive { pool }
    }

    /// Upsert M1 bars. A repeated minute replaces the row: the PK keeps one.
    pub async fn write_m1(
        &self,
        source: &str,
        symbol: &str,
        tick_size: &str,
        bars: &[Candle],
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        for bar in bars {
            let ticked = TickedCandle::new(bar, tick_size);
            sqlx::query(
                "INSERT INTO archive_candles (source, symbol, ts, open, high, low, close, volume, tick_size)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(source, symbol, ts) DO UPDATE SET
                   open = excluded.open, high = excluded.high, low = excluded.low,
                   close = excluded.close, volume = excluded.volume,
                   tick_size = excluded.tick_size",
            )
            .bind(source)
            .bind(symbol)
            .bind(ticked.time)
            .bind(ticked.open)
            .bind(ticked.high)
            .bind(ticked.low)
            .bind(ticked.close)
            .bind(ticked.volume)
            .bind(tick_size)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// Mark `[from_ts, to_ts)` complete, merging touching ranges.
    pub async fn mark_range(
        &self,
        source: &str,
        symbol: &str,
        from_ts: i64,
        to_ts: i64,
    ) -> Result<(), sqlx::Error> {
        if to_ts <= from_ts {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT from_ts, to_ts FROM archive_ranges
             WHERE source = ? AND symbol = ? AND to_ts >= ? AND from_ts <= ?
             ORDER BY from_ts",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .fetch_all(&mut *tx)
        .await?;
        let mut start = from_ts;
        let mut end = to_ts;
        for (old_from, old_to) in rows {
            start = start.min(old_from);
            end = end.max(old_to);
            sqlx::query(
                "DELETE FROM archive_ranges WHERE source = ? AND symbol = ? AND from_ts = ?",
            )
            .bind(source)
            .bind(symbol)
            .bind(old_from)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO archive_ranges (source, symbol, from_ts, to_ts) VALUES (?, ?, ?, ?)",
        )
        .bind(source)
        .bind(symbol)
        .bind(start)
        .bind(end)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }

    /// Aggregated bars in `[from_ts, to_ts)`, oldest first.
    pub async fn read(
        &self,
        source: &str,
        symbol: &str,
        from_ts: i64,
        to_ts: i64,
        timeframe: Timeframe,
    ) -> Result<Vec<Candle>, sqlx::Error> {
        let rows: Vec<(i64, i64, i64, i64, i64, f64, String)> = sqlx::query_as(
            "SELECT ts, open, high, low, close, volume, tick_size FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?
             ORDER BY ts",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .fetch_all(&self.pool)
        .await?;

        let size = timeframe.seconds();
        let mut folded: Vec<TickedCandle> = Vec::new();
        let mut current: i64 = i64::MIN;
        for (ts, open, high, low, close, volume, _) in rows {
            let start = ts - ts.rem_euclid(size);
            if start == current {
                if let Some(bar) = folded.last_mut() {
                    bar.high = bar.high.max(high);
                    bar.low = bar.low.min(low);
                    bar.close = close;
                    bar.volume += volume;
                }
            } else {
                current = start;
                folded.push(TickedCandle {
                    time: start,
                    open,
                    high,
                    low,
                    close,
                    volume,
                });
            }
        }

        let tick_size: Option<(String,)> = sqlx::query_as(
            "SELECT tick_size FROM archive_candles WHERE source = ? AND symbol = ? LIMIT 1",
        )
        .bind(source)
        .bind(symbol)
        .fetch_optional(&self.pool)
        .await?;
        let tick_size = tick_size
            .map(|(value,)| value)
            .unwrap_or_else(|| "0.00001".to_owned());
        Ok(folded.iter().map(|bar| bar.to_candle(&tick_size)).collect())
    }

    /// Known-complete ranges, merged, oldest first.
    pub async fn ranges(&self, source: &str, symbol: &str) -> Result<Vec<(i64, i64)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT from_ts, to_ts FROM archive_ranges
             WHERE source = ? AND symbol = ? ORDER BY from_ts",
        )
        .bind(source)
        .bind(symbol)
        .fetch_all(&self.pool)
        .await
    }

    /// The holes between ranges, optionally bounded by a requested window.
    /// Unbounded, only holes *between* stored ranges are reported.
    pub async fn gaps(
        &self,
        source: &str,
        symbol: &str,
        from_ts: Option<i64>,
        to_ts: Option<i64>,
    ) -> Result<Vec<(i64, i64)>, sqlx::Error> {
        let ranges = self.ranges(source, symbol).await?;
        let mut gaps = Vec::new();
        let mut previous_end = from_ts;
        for (start, end) in ranges {
            if to_ts.is_some_and(|to| start >= to) {
                break;
            }
            let start = to_ts.map_or(start, |to| start.min(to));
            if let Some(previous) = previous_end {
                let hole_from = from_ts.map_or(previous, |from| previous.max(from));
                if start > hole_from {
                    gaps.push((hole_from, start));
                }
            }
            previous_end = Some(previous_end.map_or(end, |previous| previous.max(end)));
        }
        if let (Some(previous), Some(to)) = (previous_end, to_ts) {
            if to > previous {
                gaps.push((previous, to));
            }
        }
        Ok(gaps)
    }
}

fn bad(message: &'static str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message)
}

#[derive(Deserialize)]
pub struct CandleQuery {
    pub symbol: String,
    pub from: i64,
    pub to: i64,
    #[serde(default = "default_tf")]
    pub tf: String,
}

fn default_tf() -> String {
    "M1".to_owned()
}

#[derive(Serialize)]
pub struct Gap {
    pub from: i64,
    pub to: i64,
}

#[derive(Deserialize)]
pub struct GapQuery {
    pub symbol: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

pub async fn candles(
    State(state): State<AppState>,
    Query(query): Query<CandleQuery>,
) -> Result<Json<Vec<Candle>>, ApiError> {
    let timeframe = Timeframe::parse(&query.tf)
        .ok_or_else(|| bad("tf must be M1, M5, M15, M30, H1, H4 or D1"))?;
    if query.to <= query.from {
        return Err(bad("`to` must be after `from`"));
    }
    if query.to - query.from > MAX_RANGE_SECONDS {
        return Err(bad("at most 31 days per request"));
    }
    let (source, symbol) = split_id(&query.symbol);
    let bars = Archive::new(state.pool.clone())
        .read(source, symbol, query.from, query.to, timeframe)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(bars))
}

pub async fn gaps(
    State(state): State<AppState>,
    Query(query): Query<GapQuery>,
) -> Result<Json<Vec<Gap>>, ApiError> {
    if let (Some(from), Some(to)) = (query.from, query.to) {
        if to <= from {
            return Err(bad("`to` must be after `from`"));
        }
    }
    let (source, symbol) = split_id(&query.symbol);
    let gaps = Archive::new(state.pool.clone())
        .gaps(source, symbol, query.from, query.to)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(
        gaps.into_iter()
            .map(|(from, to)| Gap { from, to })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_decimals_and_prices_round_trip() {
        assert_eq!(decimals("0.01"), 2);
        assert_eq!(decimals("0.01000000"), 2);
        assert_eq!(decimals("1"), 0);
        assert_eq!(decimals("1e-4"), 4);
        let bar = Candle {
            time: 0,
            open: 47543.79,
            high: 47544.0,
            low: 47543.5,
            close: 47543.8,
            volume: 1.0,
        };
        let ticked = TickedCandle::new(&bar, "0.01000000");
        assert_eq!(ticked.high, 4_754_400);
        assert_eq!(ticked.to_candle("0.01").open, 47543.79);
        assert_eq!(split_id("binance:BTCUSDT"), ("binance", "BTCUSDT"));
        assert_eq!(split_id("EURUSD"), ("oanda", "EURUSD"));
    }
}

// ── Backfill and keep-up (38.3) ──────────────────────────────────────────────

/// Fetch M1 bars of one venue instrument: `(source, native name, from, to)`
/// with `to` exclusive, UTC seconds. A seam so tests can fake a flaky venue.
pub type Fetch =
    Arc<dyn Fn(SourceId, String, i64, i64) -> BoxFuture<Result<Vec<Candle>, String>> + Send + Sync>;

/// The venue's own instrument name and tick-size string for a terminal id.
pub type Resolve =
    Arc<dyn Fn(SourceId, String) -> BoxFuture<Result<(String, String), String>> + Send + Sync>;

/// What to archive. Every field is overridable from the environment so the box
/// can widen or narrow a run without a rebuild.
#[derive(Debug, Clone)]
pub struct BackfillConfig {
    pub symbols: Vec<String>,
    pub days: i64,
    /// M1 bars per request.
    pub chunk: usize,
    /// Requests per symbol per pass: a pass stays bounded and resumable.
    pub max_chunks: usize,
    /// Pause between requests, on top of whatever the client already waits.
    pub rate_delay: Duration,
    pub interval: Duration,
}

impl Default for BackfillConfig {
    fn default() -> Self {
        BackfillConfig {
            symbols: Vec::new(),
            days: 365,
            chunk: 1_000,
            max_chunks: 600,
            rate_delay: Duration::from_millis(120),
            interval: Duration::from_secs(60),
        }
    }
}

impl BackfillConfig {
    /// `OCD_ARCHIVE_SYMBOLS` (default: every configured crypto pair plus the
    /// OANDA ids the box trades) and `OCD_ARCHIVE_DAYS` (default 365).
    pub fn from_env(config: &Config) -> Self {
        let symbols = match std::env::var("OCD_ARCHIVE_SYMBOLS") {
            Ok(value) if !value.trim().is_empty() => value
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => {
                let mut symbols = config.crypto_symbols.clone();
                for id in ["EURUSD", "GBPUSD", "XAUUSD", "NAS100_USD"] {
                    if !symbols.iter().any(|known| known == id) {
                        symbols.push(id.to_owned());
                    }
                }
                symbols
            }
        };
        let mut settings = BackfillConfig {
            symbols,
            ..BackfillConfig::default()
        };
        if let Ok(days) = std::env::var("OCD_ARCHIVE_DAYS")
            .unwrap_or_default()
            .parse::<i64>()
        {
            if days > 0 {
                settings.days = days;
            }
        }
        settings
    }

    /// The window the archive aims to cover: the last whole minute back to
    /// `days` before it.
    fn window(&self, now: i64) -> (i64, i64) {
        let end = now - now.rem_euclid(60);
        (end - self.days * 86_400, end)
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct PassSummary {
    pub symbols: usize,
    pub requests: usize,
    pub bars: usize,
    pub failures: usize,
}

pub struct Backfiller {
    pub config: BackfillConfig,
    fetch: Fetch,
    resolve: Resolve,
    pool: SqlitePool,
}

impl Backfiller {
    pub fn new(config: BackfillConfig, pool: SqlitePool, fetch: Fetch, resolve: Resolve) -> Self {
        Backfiller {
            config,
            fetch,
            resolve,
            pool,
        }
    }

    /// Production seams: the installed venue clients and their instrument lists.
    pub fn live(state: AppState, config: BackfillConfig) -> Self {
        let pool = state.pool.clone();
        let fetch_state = state.clone();
        let fetch: Fetch = Arc::new(move |source, native, from, to| {
            let state = fetch_state.clone();
            Box::pin(async move {
                let market = state
                    .source(source)
                    .ok_or_else(|| format!("{} is not configured", source.venue()))?;
                let count = (((to - from) / 60).max(1)) as usize;
                let bars = market
                    .candles(CandleRequest {
                        instrument: native,
                        timeframe: "M1".to_owned(),
                        limit: Some(count),
                        from_ms: None,
                        to_ms: Some(to * 1_000),
                    })
                    .await?;
                // `oanda::Candle` keeps a whole-number volume; the archive
                // keeps the float the venue sent.
                Ok(bars
                    .into_iter()
                    .map(|bar| Candle {
                        time: bar.time,
                        open: bar.open,
                        high: bar.high,
                        low: bar.low,
                        close: bar.close,
                        volume: bar.volume as f64,
                    })
                    .collect())
            })
        });
        let resolve_state = state.clone();
        let resolve: Resolve = Arc::new(move |source, id| {
            let state = resolve_state.clone();
            Box::pin(async move { resolve_instrument(&state, source, &id).await })
        });
        Backfiller::new(config, pool, fetch, resolve)
    }

    /// One bounded pass over every configured symbol: oldest gaps first, at
    /// most `max_chunks` fetches per symbol. A failure stops that symbol and
    /// the next pass resumes it; nothing is lost and nothing is written twice.
    pub async fn pass(&self, now: i64) -> PassSummary {
        let mut summary = PassSummary::default();
        for id in &self.config.symbols {
            match self.fill_symbol(id, now, &mut summary).await {
                Ok(()) => summary.symbols += 1,
                Err(error) => {
                    summary.failures += 1;
                    tracing::warn!(%error, symbol = %id, "archive pass");
                }
            }
        }
        summary
    }

    async fn fill_symbol(
        &self,
        id: &str,
        now: i64,
        summary: &mut PassSummary,
    ) -> Result<(), String> {
        let venue = VenueSymbol::parse(id)?;
        let (source, key) = split_id(id);
        let (native, tick_size) = (self.resolve)(venue.source, id.to_owned()).await?;
        let (start, end) = self.config.window(now);
        if end <= start {
            return Ok(());
        }
        let archive = Archive::new(self.pool.clone());
        let gaps = archive
            .gaps(source, key, Some(start), Some(end))
            .await
            .map_err(|error| error.to_string())?;
        let mut budget = self.config.max_chunks;
        for (mut from, to) in gaps {
            while from < to && budget > 0 {
                let window_end = (from + self.config.chunk as i64 * 60).min(to);
                let bars = (self.fetch)(venue.source, native.clone(), from, window_end)
                    .await
                    .map_err(|error| format!("fetch {id} {from}..{window_end}: {error}"))?;
                summary.requests += 1;
                budget -= 1;
                let clipped: Vec<Candle> = bars
                    .into_iter()
                    .filter(|bar| bar.time >= from && bar.time < window_end)
                    .collect();
                summary.bars += clipped.len();
                archive
                    .write_m1(source, key, &tick_size, &clipped)
                    .await
                    .map_err(|error| error.to_string())?;
                // A successful fetch means the venue had nothing else in the
                // window (a weekend, a halt), so the window is complete.
                archive
                    .mark_range(source, key, from, window_end)
                    .await
                    .map_err(|error| error.to_string())?;
                from = window_end;
                if self.config.rate_delay > Duration::ZERO {
                    tokio::time::sleep(self.config.rate_delay).await;
                }
            }
            if budget == 0 {
                break;
            }
        }
        Ok(())
    }
}

async fn resolve_instrument(
    state: &AppState,
    source: SourceId,
    id: &str,
) -> Result<(String, String), String> {
    let market = state
        .source(source)
        .ok_or_else(|| format!("{} is not configured", source.venue()))?;
    let instruments = market.instruments().await?;
    let wanted = VenueSymbol::parse(id)?.format();
    // `symbols()` may reorder: Binance sorts by name, so a position in that
    // list is not a position in `instruments`. Map one instrument at a time
    // and keep the instrument whose derived id matches.
    for instrument in &instruments {
        let derived = market.symbols(std::slice::from_ref(instrument));
        if derived.first().is_some_and(|symbol| symbol.id == wanted) {
            return Ok((
                instrument.name.clone(),
                format!("1e-{}", instrument.display_precision),
            ));
        }
    }
    Err(format!("{id} is not listed"))
}

/// Keep the archive filling: one bounded pass, wait `interval`, repeat. A
/// restart picks up at the first hole because progress is the database itself.
/// Live bars arrive the same way: every pass covers up to the last closed
/// minute, so the tick bus needs no second writer.
pub fn spawn(state: AppState) {
    let config = state.archive_config();
    if config.symbols.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let backfiller = Backfiller::live(state, config.clone());
        loop {
            let summary = backfiller.pass(crate::now_seconds()).await;
            if summary.requests > 0 || summary.failures > 0 {
                tracing::info!(
                    requests = summary.requests,
                    bars = summary.bars,
                    failures = summary.failures,
                    "archive pass finished"
                );
            }
            tokio::time::sleep(config.interval).await;
        }
    });
}

#[derive(Serialize)]
pub struct SymbolStatus {
    pub symbol: String,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub gaps: usize,
    pub rows: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveStatus {
    pub db_bytes: i64,
    pub symbols: Vec<SymbolStatus>,
}

/// Per symbol coverage plus the whole database file, so an operator can watch
/// the fill without opening SQLite. `dbBytes` is `page_count * page_size`.
pub async fn status(State(state): State<AppState>) -> Result<Json<ArchiveStatus>, ApiError> {
    let config = state.archive_config();
    let (start, end) = config.window(crate::now_seconds());
    let archive = Archive::new(state.pool.clone());
    let pages: (i64,) = sqlx::query_as("PRAGMA page_count")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let page_size: (i64,) = sqlx::query_as("PRAGMA page_size")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    let mut symbols = Vec::new();
    for id in &config.symbols {
        let (source, key) = split_id(id);
        let ranges = archive
            .ranges(source, key)
            .await
            .map_err(ApiError::internal)?;
        let rows: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM archive_candles WHERE source = ? AND symbol = ?")
                .bind(source)
                .bind(key)
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        let gaps = archive
            .gaps(source, key, Some(start), Some(end))
            .await
            .map_err(ApiError::internal)?
            .len();
        symbols.push(SymbolStatus {
            symbol: id.clone(),
            from: ranges.first().map(|(from, _)| *from),
            to: ranges.last().map(|(_, to)| *to),
            gaps,
            rows: rows.0,
        });
    }
    Ok(Json(ArchiveStatus {
        db_bytes: pages.0 * page_size.0,
        symbols,
    }))
}

#[cfg(test)]
mod backfill_tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    use super::*;

    fn bar(time: i64) -> Candle {
        Candle {
            time,
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 1.0,
        }
    }

    #[tokio::test]
    async fn a_rate_limited_fetch_resumes_without_duplicates_and_gaps_shrink() {
        let pool = crate::db::open_memory().await.expect("db");
        let calls = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(Mutex::new(Vec::<i64>::new()));
        let seen = calls.clone();
        let failed_at = failed.clone();
        let fetch: Fetch = Arc::new(move |_source, _native, from, to| {
            let seen = seen.clone();
            let failed_at = failed_at.clone();
            Box::pin(async move {
                let nth = seen.fetch_add(1, Ordering::SeqCst) + 1;
                // Second request of the first pass dies: the venue is unhappy.
                if nth == 2 {
                    failed_at.lock().expect("failed").push(from);
                    return Err("rate limited".to_owned());
                }
                Ok((from..to).step_by(60).map(bar).collect())
            })
        });
        let resolve: Resolve = Arc::new(|_source, _id| {
            Box::pin(async move { Ok(("BTCUSDT".to_owned(), "1e-2".to_owned())) })
        });
        let window = 10 * 60;
        let now = 20_000 * 60;
        let config = BackfillConfig {
            symbols: vec!["binance:BTCUSDT".to_owned()],
            days: 1,
            chunk: window as usize / 60,
            max_chunks: 200,
            rate_delay: Duration::ZERO,
            interval: Duration::ZERO,
        };
        let backfiller = Backfiller::new(config.clone(), pool.clone(), fetch, resolve);

        // The first pass hits the failure and stops this symbol.
        let first = backfiller.pass(now).await;
        assert_eq!(first.failures, 1);
        let wanted = (config.window(now).0..config.window(now).1)
            .step_by(60)
            .count();
        let rows_after_first: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_candles")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert!(rows_after_first.0 > 0);
        assert!(rows_after_first.0 < wanted as i64, "stopped at the failure");

        // The next pass resumes at the hole and finishes the window.
        let second = backfiller.pass(now).await;
        assert_eq!(second.failures, 0);
        assert_eq!(
            sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM archive_candles")
                .fetch_one(&pool)
                .await
                .expect("count")
                .0,
            wanted as i64
        );
        let archive = Archive::new(pool.clone());
        assert!(archive
            .gaps(
                "binance",
                "BTCUSDT",
                Some(config.window(now).0),
                Some(config.window(now).1)
            )
            .await
            .expect("gaps")
            .is_empty());
        // Each minute exactly once: the retried window rewrote the same keys.
        assert_eq!(
            sqlx::query_as::<_, (i64,)>(
                "SELECT COUNT(*) FROM (SELECT DISTINCT source, symbol, ts FROM archive_candles)"
            )
            .fetch_one(&pool)
            .await
            .expect("distinct")
            .0,
            sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM archive_candles")
                .fetch_one(&pool)
                .await
                .expect("count")
                .0
        );
        // The retried request started exactly where the failure stopped, and
        // the single merged range covers it.
        let retried = failed.lock().expect("failed").clone();
        assert_eq!(retried.len(), 1);
        let ranges = archive.ranges("binance", "BTCUSDT").await.expect("ranges");
        assert_eq!(ranges.len(), 1);
        assert!(ranges[0].0 <= retried[0] && retried[0] < ranges[0].1);
    }

    /// The box filled BTCUSDT with another pair's prices because Binance
    /// returns `symbols()` sorted by name while `instruments` keeps the venue
    /// order; an index from one list addressed the other.
    #[tokio::test]
    async fn the_instrument_is_found_by_id_not_by_the_sorted_list_position() {
        use crate::{
            oanda::{Candle, CandleRequest, Instrument, Symbol},
            pricing::{BoxFuture, LineFeed},
            source::{MarketSource, SourceId},
        };

        struct SortedSource {
            instruments: Vec<Instrument>,
        }

        impl MarketSource for SortedSource {
            fn id(&self) -> SourceId {
                SourceId::BinanceSpot
            }
            fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
                let instruments = self.instruments.clone();
                Box::pin(async move { Ok(instruments) })
            }
            fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
                let mut symbols: Vec<Symbol> = instruments
                    .iter()
                    .map(|instrument| Symbol {
                        id: format!("binance:{}", instrument.name),
                        name: format!("binance:{}", instrument.name),
                        display_name: Some(instrument.display_name.clone()),
                        category: "CRYPTO".to_owned(),
                        contract_size: 1.0,
                        tick_size: 0.01,
                        tick_value: 0.01,
                        margin_percent: 100.0,
                        max_leverage: 1.0,
                        commission: 0.0,
                        swap_long: 0.0,
                        swap_short: 0.0,
                        trading_hours_start: None,
                        trading_hours_end: None,
                        is_active: true,
                        source: "binance".to_owned(),
                        market: "spot".to_owned(),
                    })
                    .collect();
                symbols.sort_by(|a, b| a.name.cmp(&b.name));
                symbols
            }
            fn candles(&self, _: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
                Box::pin(async { Err("unused".to_owned()) })
            }
            fn stream(&self, _: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
                Box::pin(async { Err("unused".to_owned()) })
            }
        }

        fn instrument(name: &str, precision: u32) -> Instrument {
            Instrument {
                name: name.to_owned(),
                kind: "CRYPTO".to_owned(),
                display_name: name.to_owned(),
                display_precision: precision,
                margin_rate: 1.0,
            }
        }

        // Venue order: the wanted instrument is not at the sorted position.
        let state = crate::AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.add_source(Arc::new(SortedSource {
            instruments: vec![
                instrument("BTCUSDT", 2),
                instrument("0GUSDT", 6),
                instrument("ETHUSDT", 2),
            ],
        }));

        let (native, tick_size) =
            resolve_instrument(&state, SourceId::BinanceSpot, "binance:BTCUSDT")
                .await
                .expect("resolved");
        assert_eq!(native, "BTCUSDT");
        assert_eq!(tick_size, "1e-2");
    }
}

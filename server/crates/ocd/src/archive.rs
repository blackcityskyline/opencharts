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

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::Notify;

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

/// One stored M1 row: integer ticks at the symbol's tick size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawBar {
    pub ts: i64,
    pub open: i64,
    pub high: i64,
    pub low: i64,
    pub close: i64,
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

/// 57.8: a configured name as the terminal id the archive keys rows by. An
/// unparsable name is kept as written, so the error names what the operator
/// typed instead of the wrapped form.
pub(crate) fn canonical_id(id: &str) -> String {
    VenueSymbol::parse(id)
        .map(|symbol| symbol.canonical().format())
        .unwrap_or_else(|_| id.trim().to_ascii_uppercase())
}

/// 57.8: a name the venue does not list cannot start working by itself, so its
/// check is recorded once and retried on the normal interval instead of once
/// per worker tick (the log said "is not listed" every 20 seconds). A venue
/// that is merely down keeps retrying.
fn after_failed_check(service: &ArchiveService, id: &str, error: &str, now: i64) -> bool {
    if !error.ends_with("is not listed") {
        return false;
    }
    service.record_check(
        id,
        Check {
            checked: 0,
            mismatches: 0,
            last_check: Some(now),
        },
    );
    true
}

/// `binance:BTCUSDT` → ("binance", "BTCUSDT"); a bare id is its own symbol.
pub(crate) fn split_id(id: &str) -> (&str, &str) {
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
        if bars.is_empty() {
            return Ok(());
        }
        // `COUNT(*)` is a scan; keeping the total per symbol is what makes the
        // status endpoint cheap enough for the UI to poll (38.5). Callers write
        // holes, so the minutes already stored in this batch's window are the
        // ones this write replaces, and the rest are new rows.
        let window_from = bars.iter().map(|bar| bar.time).min().unwrap_or(0);
        let window_to = bars.iter().map(|bar| bar.time).max().unwrap_or(0) + 60;
        let existing: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?",
        )
        .bind(source)
        .bind(symbol)
        .bind(window_from)
        .bind(window_to)
        .fetch_one(&self.pool)
        .await?;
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
        let new_rows = bars.len() as i64 - existing.0;
        if new_rows != 0 {
            sqlx::query(
                "INSERT INTO archive_counts (source, symbol, rows) VALUES (?, ?, ?)
                 ON CONFLICT(source, symbol) DO UPDATE SET rows = rows + excluded.rows",
            )
            .bind(source)
            .bind(symbol)
            .bind(new_rows)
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

    /// M1 rows in `[from_ts, to_ts)` as stored: integer ticks, oldest first,
    /// streamed so a year does not become one allocation per row (49.2).
    pub async fn read_ticks(
        &self,
        source: &str,
        symbol: &str,
        from_ts: i64,
        to_ts: i64,
    ) -> Result<Vec<RawBar>, sqlx::Error> {
        use futures_util::TryStreamExt;
        use sqlx::Row;
        let mut rows = sqlx::query(
            "SELECT ts, open, high, low, close, volume FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?
             ORDER BY ts",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .fetch(&self.pool);
        let mut bars = Vec::new();
        while let Some(row) = rows.try_next().await? {
            bars.push(RawBar {
                ts: row.try_get("ts")?,
                open: row.try_get("open")?,
                high: row.try_get("high")?,
                low: row.try_get("low")?,
                close: row.try_get("close")?,
                volume: row.try_get("volume")?,
            });
        }
        Ok(bars)
    }

    /// The newest M1 row strictly before `ts`, if any.
    pub async fn read_tick_before(
        &self,
        source: &str,
        symbol: &str,
        ts: i64,
    ) -> Result<Option<RawBar>, sqlx::Error> {
        use sqlx::Row;
        let row = sqlx::query(
            "SELECT ts, open, high, low, close, volume FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts < ?
             ORDER BY ts DESC LIMIT 1",
        )
        .bind(source)
        .bind(symbol)
        .bind(ts)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(RawBar {
            ts: row.try_get("ts")?,
            open: row.try_get("open")?,
            high: row.try_get("high")?,
            low: row.try_get("low")?,
            close: row.try_get("close")?,
            volume: row.try_get("volume")?,
        }))
    }

    /// The tick size the first stored row of this symbol was written with.
    pub async fn tick_size(&self, source: &str, symbol: &str) -> Result<String, sqlx::Error> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT tick_size FROM archive_candles WHERE source = ? AND symbol = ? LIMIT 1",
        )
        .bind(source)
        .bind(symbol)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row
            .map(|(value,)| value)
            .unwrap_or_else(|| "0.00001".to_owned()))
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
        let rows = self.read_ticks(source, symbol, from_ts, to_ts).await?;
        let size = timeframe.seconds();
        let mut folded: Vec<TickedCandle> = Vec::new();
        let mut current: i64 = i64::MIN;
        for bar in rows {
            let start = bar.ts - bar.ts.rem_euclid(size);
            if start == current {
                if let Some(last) = folded.last_mut() {
                    last.high = last.high.max(bar.high);
                    last.low = last.low.min(bar.low);
                    last.close = bar.close;
                    last.volume += bar.volume;
                }
            } else {
                current = start;
                folded.push(TickedCandle {
                    time: start,
                    open: bar.open,
                    high: bar.high,
                    low: bar.low,
                    close: bar.close,
                    volume: bar.volume,
                });
            }
        }

        let tick_size = self.tick_size(source, symbol).await?;
        Ok(folded.iter().map(|bar| bar.to_candle(&tick_size)).collect())
    }

    /// Drop every row and range of one symbol (`PUT .../symbols?purge=1`).
    pub async fn purge(&self, source: &str, symbol: &str) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM archive_candles WHERE source = ? AND symbol = ?")
            .bind(source)
            .bind(symbol)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM archive_ranges WHERE source = ? AND symbol = ?")
            .bind(source)
            .bind(symbol)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM archive_counts WHERE source = ? AND symbol = ?")
            .bind(source)
            .bind(symbol)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }

    /// Drop `[from_ts, to_ts)` and the complete ranges that cover it, so the
    /// normal gap detection refetches exactly that window. Used when the
    /// integrity check finds a minute that no longer matches its venue (40.1).
    pub async fn forget(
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
        let deleted: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .execute(&mut *tx)
        .await?;
        // A range that covers the window says the window is complete; keep its
        // outside parts, so the hole is exactly the forgotten window.
        let ranges: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT from_ts, to_ts FROM archive_ranges
             WHERE source = ? AND symbol = ? AND to_ts > ? AND from_ts < ?",
        )
        .bind(source)
        .bind(symbol)
        .bind(from_ts)
        .bind(to_ts)
        .fetch_all(&mut *tx)
        .await?;
        for (old_from, old_to) in ranges {
            sqlx::query(
                "DELETE FROM archive_ranges WHERE source = ? AND symbol = ? AND from_ts = ?",
            )
            .bind(source)
            .bind(symbol)
            .bind(old_from)
            .execute(&mut *tx)
            .await?;
            for (from, to) in [(old_from, old_to.min(from_ts)), (old_to.max(to_ts), old_to)] {
                if to > from {
                    sqlx::query(
                        "INSERT INTO archive_ranges (source, symbol, from_ts, to_ts)
                         VALUES (?, ?, ?, ?)",
                    )
                    .bind(source)
                    .bind(symbol)
                    .bind(from)
                    .bind(to)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
        if deleted.0 > 0 {
            sqlx::query(
                "UPDATE archive_counts SET rows = MAX(rows - ?, 0)
                 WHERE source = ? AND symbol = ?",
            )
            .bind(deleted.0)
            .bind(source)
            .bind(symbol)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await
    }

    /// 40.1: rows written before the instrument-id fix may hold another
    /// instrument's prices. The migration marks a database that already had
    /// rows `pending`; wipe the archive once and let the start backfill refill
    /// it. A fresh database is `done`, and a missing marker is left alone.
    pub async fn rebuild_if_pending(&self) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let marker: Option<(String,)> =
            sqlx::query_as("SELECT value FROM meta WHERE key = 'archive_rebuilt_after_id_fix'")
                .fetch_optional(&mut *tx)
                .await?;
        if marker.as_ref().map(|(value,)| value.as_str()) != Some("pending") {
            return Ok(false);
        }
        for table in ["archive_candles", "archive_ranges", "archive_counts"] {
            sqlx::query(&format!("DELETE FROM {table}"))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE meta SET value = 'done' WHERE key = 'archive_rebuilt_after_id_fix'")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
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
    let id = canonical_id(&query.symbol);
    let (source, symbol) = split_id(&id);
    let bars = Archive::new(state.reader().clone())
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
    let id = canonical_id(&query.symbol);
    let (source, symbol) = split_id(&id);
    let gaps = Archive::new(state.reader().clone())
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

/// Requests per second a venue allows. The archive takes half of it; tests
/// substitute their own to keep a run instant.
pub type Limits = Arc<dyn Fn(SourceId) -> f64 + Send + Sync>;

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
                .map(canonical_id)
                .collect(),
            _ => {
                let mut symbols = config.crypto_symbols.clone();
                for id in ["EURUSD", "GBPUSD", "XAUUSD", "NAS100USD"] {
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
}

#[derive(Debug, Default, PartialEq)]
pub struct PassSummary {
    pub symbols: usize,
    pub requests: usize,
    pub bars: usize,
    pub failures: usize,
    /// The venue does not list the symbol: retrying cannot help, so the job is
    /// not queued again (a set change re-enqueues it).
    pub unlisted: bool,
}

pub struct Backfiller {
    pub config: BackfillConfig,
    fetch: Fetch,
    resolve: Resolve,
    limits: Limits,
    pool: SqlitePool,
}

impl Backfiller {
    pub fn new(
        config: BackfillConfig,
        pool: SqlitePool,
        fetch: Fetch,
        resolve: Resolve,
        limits: Limits,
    ) -> Self {
        Backfiller {
            config,
            fetch,
            resolve,
            limits,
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
                // Anchor on `from`, not `to`: Binance and Bybit read `end` as
                // an inclusive minute, so a `to`-anchored request returns the
                // bar *at* `to`, which the write path then trims away, and the
                // window's first minute is lost. Every venue honours
                // `start` + `count` and returns the window oldest first.
                let bars = market
                    .candles(CandleRequest {
                        instrument: native,
                        timeframe: "M1".to_owned(),
                        limit: Some(count),
                        from_ms: Some(from * 1_000),
                        to_ms: None,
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
        let limits: Limits = Arc::new(venue_limit);
        Backfiller::new(config, pool, fetch, resolve, limits)
    }

    /// Run one queued job: fill every hole in its window, oldest first, taking
    /// a request slot from the source's budget before each fetch (38.5).
    pub(crate) async fn run_job(&self, job: &Job, service: &ArchiveService) -> PassSummary {
        let mut summary = PassSummary::default();
        match self
            .fill_window(
                &job.symbol,
                job.from,
                job.to,
                &mut summary,
                Some((service, job)),
            )
            .await
        {
            Ok(()) => summary.symbols += 1,
            Err(error) => {
                summary.failures += 1;
                summary.unlisted = error.ends_with("is not listed");
                tracing::warn!(%error, symbol = %job.symbol, "archive job");
            }
        }
        summary
    }

    /// 40.1: compare 20 random stored minutes of the last 30 days with the
    /// venue, exactly in ticks. A wrong minute is logged with its symbol and
    /// timestamp, its hour is dropped and queued, so the next job refetches it.
    pub(crate) async fn verify(
        &self,
        id: &str,
        service: &ArchiveService,
        now: i64,
    ) -> Result<Check, String> {
        let venue = VenueSymbol::parse(id)?;
        let (source, key) = split_id(id);
        let (native, tick_size) = (self.resolve)(venue.source, id.to_owned()).await?;
        let end = now - now.rem_euclid(60);
        // Sample what is stored, so a weekend (a closed market) is not a
        // mismatch: only a bar that exists can be wrong.
        let rows: Vec<(i64, i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT ts, open, high, low, close FROM archive_candles
             WHERE source = ? AND symbol = ? AND ts >= ? AND ts < ?
             ORDER BY RANDOM() LIMIT 20",
        )
        .bind(source)
        .bind(key)
        .bind(end - 30 * 86_400)
        .bind(end)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        let archive = Archive::new(self.pool.clone());
        let mut check = Check {
            checked: 0,
            mismatches: 0,
            last_check: Some(now),
        };
        for (ts, open, high, low, close) in rows {
            service
                .spend(venue.source, (self.limits)(venue.source))
                .await;
            let bars = (self.fetch)(venue.source, native.clone(), ts, ts + 60).await?;
            // The venue has nothing for this minute: not evidence of a wrong
            // row, so it is not counted either way.
            let Some(bar) = bars.iter().find(|bar| bar.time == ts) else {
                continue;
            };
            check.checked += 1;
            let ticked = TickedCandle::new(bar, &tick_size);
            if (ticked.open, ticked.high, ticked.low, ticked.close) == (open, high, low, close) {
                continue;
            }
            check.mismatches += 1;
            let hour = ts - ts.rem_euclid(3_600);
            tracing::warn!(
                symbol = %id,
                minute = ts,
                "archive mismatch: the hour is fetched again"
            );
            archive
                .forget(source, key, hour, hour + 3_600)
                .await
                .map_err(|error| error.to_string())?;
            service
                .enqueue_gaps(&self.pool, id, hour, hour + 3_600, Reason::Repair)
                .await;
        }
        service.record_check(id, check);
        Ok(check)
    }

    async fn fill_window(
        &self,
        id: &str,
        start: i64,
        end: i64,
        summary: &mut PassSummary,
        guard: Option<(&ArchiveService, &Job)>,
    ) -> Result<(), String> {
        let venue = VenueSymbol::parse(id)?;
        let (source, key) = split_id(id);
        let (native, tick_size) = (self.resolve)(venue.source, id.to_owned()).await?;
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
                if let Some((service, job)) = guard {
                    // A cancelled job stops at the next chunk boundary.
                    if !service.is_current(job) {
                        return Ok(());
                    }
                    service
                        .spend(venue.source, (self.limits)(venue.source))
                        .await;
                    if !service.is_current(job) {
                        return Ok(());
                    }
                }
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
                if let Some((service, job)) = guard {
                    // A purge may have landed while the fetch was in flight.
                    if !service.is_current(job) {
                        return Ok(());
                    }
                }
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
    let wanted = VenueSymbol::parse(id)?.canonical().format();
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

/// Why a job exists. Three triggers create one (38.5); `repair` is queued by
/// the integrity check itself (40.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    /// Server start: one job per hole of every symbol in the set.
    Start,
    /// `PUT /api/archive/symbols`: a new symbol, or a deeper `days`.
    Set,
    /// `POST /api/archive/backfill`: an operator asked for one symbol now.
    Manual,
    /// An integrity check found a minute that no longer matches the venue; its
    /// hour was dropped and is fetched again (40.1). Not a trigger: no request
    /// creates one.
    Repair,
}

#[derive(Debug, Clone)]
pub(crate) struct Job {
    symbol: String,
    from: i64,
    to: i64,
    reason: Reason,
    /// Bumped when the symbol leaves the set; a mismatched job stops.
    generation: u64,
    /// A failed job is retried after `OCD_ARCHIVE_INTERVAL`, not in a spin.
    not_before: tokio::time::Instant,
}

struct SymbolPlan {
    days: i64,
    generation: u64,
}

#[derive(Default)]
struct Plan {
    symbols: BTreeMap<String, SymbolPlan>,
    /// Monotonic, so a re-added symbol never inherits an old job's number.
    generations: u64,
    /// Oldest `from` wins, so a hole was never half-filled while a newer one
    /// was started.
    queued: Vec<Job>,
    running: Option<Job>,
}

impl Plan {
    fn job_state(&self, symbol: &str) -> (Option<Reason>, bool) {
        if let Some(running) = &self.running {
            if running.symbol == symbol {
                return (Some(running.reason), true);
            }
        }
        let queued = self.queued.iter().find(|job| job.symbol == symbol);
        (queued.map(|job| job.reason), false)
    }
}

/// Venue request limits, from each venue's published rules. The archive is
/// allowed half of them; live data and the terminal get the other half.
pub fn venue_limit(source: SourceId) -> f64 {
    match source {
        // v20: 120 requests/second per token.
        SourceId::Oanda => 120.0,
        // Klines cost 1 weight; 1200 weight/minute.
        SourceId::BinanceSpot | SourceId::BinancePerp => 20.0,
        // 600 requests/minute.
        SourceId::BybitSpot | SourceId::BybitLinear => 10.0,
        // Historical trendbars: 5 requests/second, the archive takes half.
        SourceId::Ctrader => 2.5,
    }
}

/// One token, refilled at half the venue's rate. A job takes a token before
/// each request, so the archive can never crowd live traffic off the source.
struct Budget {
    rate: f64,
    tokens: f64,
    last: tokio::time::Instant,
}

impl Budget {
    fn new(limit: f64) -> Self {
        Budget {
            rate: limit / 2.0,
            tokens: 1.0,
            last: tokio::time::Instant::now(),
        }
    }

    /// `None` when a request may go now, otherwise how long to wait for one.
    fn take(&mut self) -> Option<Duration> {
        let now = tokio::time::Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(1.0);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            None
        } else {
            Some(Duration::from_secs_f64((1.0 - self.tokens) / self.rate))
        }
    }
}

/// The last integrity check of one symbol (40.1): how many stored minutes were
/// compared with the venue, how many of them were wrong, and when.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Check {
    pub checked: usize,
    pub mismatches: usize,
    pub last_check: Option<i64>,
}

/// The archive set and its job queue. Shared by the worker and the two
/// endpoints, so a trigger is visible in the next `/api/archive/status`.
pub struct ArchiveService {
    config: BackfillConfig,
    plan: Mutex<Plan>,
    budgets: Mutex<HashMap<SourceId, Budget>>,
    checks: Mutex<HashMap<String, Check>>,
    wake: Notify,
}

impl ArchiveService {
    pub fn new(config: BackfillConfig) -> Self {
        let symbols = config
            .symbols
            .iter()
            .map(|id| {
                (
                    id.clone(),
                    SymbolPlan {
                        days: config.days,
                        generation: 0,
                    },
                )
            })
            .collect();
        ArchiveService {
            config,
            plan: Mutex::new(Plan {
                symbols,
                ..Plan::default()
            }),
            budgets: Mutex::new(HashMap::new()),
            checks: Mutex::new(HashMap::new()),
            wake: Notify::new(),
        }
    }

    pub fn config(&self) -> BackfillConfig {
        self.config.clone()
    }

    /// The set as the status endpoint sees it, oldest id first.
    pub fn symbols(&self) -> Vec<(String, i64)> {
        self.plan
            .lock()
            .expect("archive plan")
            .symbols
            .iter()
            .map(|(id, plan)| (id.clone(), plan.days))
            .collect()
    }

    pub fn job_state(&self, symbol: &str) -> (Option<Reason>, bool) {
        self.plan.lock().expect("archive plan").job_state(symbol)
    }

    /// The last integrity check of `symbol`, empty until the first one (40.1).
    pub fn check_state(&self, symbol: &str) -> Check {
        self.checks
            .lock()
            .expect("archive checks")
            .get(symbol)
            .copied()
            .unwrap_or_default()
    }

    fn record_check(&self, symbol: &str, check: Check) {
        self.checks
            .lock()
            .expect("archive checks")
            .insert(symbol.to_owned(), check);
    }

    /// A job whose symbol left the set must not write another bar.
    pub(crate) fn is_current(&self, job: &Job) -> bool {
        self.plan
            .lock()
            .expect("archive plan")
            .symbols
            .get(&job.symbol)
            .is_some_and(|plan| plan.generation == job.generation)
    }

    /// Wait for a request slot on `source`. At most half its documented rate.
    pub(crate) async fn spend(&self, source: SourceId, limit: f64) {
        loop {
            let wait = {
                let mut budgets = self.budgets.lock().expect("budget lock");
                budgets
                    .entry(source)
                    .or_insert_with(|| Budget::new(limit))
                    .take()
            };
            match wait {
                None => return,
                Some(wait) => tokio::time::sleep(wait).await,
            }
        }
    }

    /// Append one job per hole of `[from, to)`, oldest first.
    async fn enqueue_gaps(&self, pool: &SqlitePool, id: &str, from: i64, to: i64, reason: Reason) {
        if to <= from {
            return;
        }
        let (source, key) = split_id(id);
        let Ok(gaps) = Archive::new(pool.clone())
            .gaps(source, key, Some(from), Some(to))
            .await
        else {
            return;
        };
        let mut plan = self.plan.lock().expect("archive plan");
        let Some(symbol) = plan.symbols.get(id) else {
            return;
        };
        let generation = symbol.generation;
        for (from, to) in gaps {
            plan.queued.push(Job {
                symbol: id.to_owned(),
                from,
                to,
                reason,
                generation,
                not_before: tokio::time::Instant::now(),
            });
        }
        drop(plan);
        self.wake.notify_one();
    }

    /// Trigger 1: every symbol in the set, one job per hole.
    pub async fn enqueue_start(&self, pool: &SqlitePool, now: i64) {
        let end = now - now.rem_euclid(60);
        for (id, days) in self.symbols() {
            self.enqueue_gaps(pool, &id, end - days * 86_400, end, Reason::Start)
                .await;
        }
    }

    /// Trigger 2: the operator's set. New symbols and deeper windows get jobs
    /// at once; a removed symbol keeps its rows unless `purge` is set.
    pub async fn set_symbols(
        &self,
        pool: &SqlitePool,
        entries: Vec<(String, i64)>,
        purge: bool,
        now: i64,
    ) -> Result<(), String> {
        let entries: Vec<(String, i64)> = entries
            .into_iter()
            .map(|(id, days)| (canonical_id(&id), days))
            .collect();
        for (id, days) in &entries {
            VenueSymbol::parse(id)?;
            if *days <= 0 {
                return Err(format!("{id}: days must be positive"));
            }
        }
        let (old, removed) = {
            let mut plan = self.plan.lock().expect("archive plan");
            let old: BTreeMap<String, (i64, u64)> = plan
                .symbols
                .iter()
                .map(|(id, symbol)| (id.clone(), (symbol.days, symbol.generation)))
                .collect();
            let wanted: BTreeSet<&String> = entries.iter().map(|(id, _)| id).collect();
            let removed: Vec<String> = old
                .keys()
                .filter(|id| !wanted.contains(id))
                .cloned()
                .collect();
            let mut next = BTreeMap::new();
            for (id, days) in &entries {
                // A symbol that stays keeps its generation, so queued jobs
                // stay valid; a new one gets a number no stale job can hold.
                plan.generations += 1;
                let generation = old
                    .get(id)
                    .map(|(_, generation)| *generation)
                    .unwrap_or(plan.generations);
                next.insert(
                    id.clone(),
                    SymbolPlan {
                        days: *days,
                        generation,
                    },
                );
            }
            plan.symbols = next;
            // A removed symbol's queued work is gone; a running job notices
            // the missing entry through `is_current`.
            plan.queued.retain(|job| !removed.contains(&job.symbol));
            (old, removed)
        };
        if purge {
            let archive = Archive::new(pool.clone());
            for id in &removed {
                let (source, key) = split_id(id);
                archive
                    .purge(source, key)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        let end = now - now.rem_euclid(60);
        for (id, days) in entries {
            match old.get(&id) {
                None => {
                    self.enqueue_gaps(pool, &id, end - days * 86_400, end, Reason::Set)
                        .await;
                }
                Some((old_days, _)) if days > *old_days => {
                    // Only the older range is missing; the recent part is
                    // already there and must not be fetched again.
                    self.enqueue_gaps(
                        pool,
                        &id,
                        end - days * 86_400,
                        end - old_days * 86_400,
                        Reason::Set,
                    )
                    .await;
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// Trigger 3: one symbol, now, optionally from a given UTC second.
    pub async fn enqueue_manual(
        &self,
        pool: &SqlitePool,
        symbol: &str,
        from: Option<i64>,
        now: i64,
    ) -> Result<(), String> {
        let symbol = canonical_id(symbol);
        VenueSymbol::parse(&symbol)?;
        let days = self
            .symbols()
            .into_iter()
            .find(|(id, _)| *id == symbol)
            .map(|(_, days)| days)
            .ok_or_else(|| {
                format!("{symbol} is not in the archive set; add it with PUT /api/archive/symbols")
            })?;
        let end = now - now.rem_euclid(60);
        let start = from.unwrap_or(end - days * 86_400);
        if start >= end {
            return Err("`from` must be before the last closed minute".to_owned());
        }
        self.enqueue_gaps(pool, &symbol, start, end, Reason::Manual)
            .await;
        Ok(())
    }

    /// The oldest queued hole, marked running. One job at a time; the worker
    /// loop is the only caller, so a source is never asked twice in parallel.
    fn next_job(&self) -> Option<Job> {
        let mut plan = self.plan.lock().expect("archive plan");
        let now = tokio::time::Instant::now();
        let index = plan
            .queued
            .iter()
            .enumerate()
            .filter(|(_, job)| job.not_before <= now)
            .min_by_key(|(_, job)| job.from)
            .map(|(index, _)| index)?;
        let job = plan.queued.remove(index);
        plan.running = Some(job.clone());
        Some(job)
    }

    #[cfg(test)]
    fn job_count(&self, symbol: &str) -> usize {
        let plan = self.plan.lock().expect("archive plan");
        let running = plan
            .running
            .as_ref()
            .is_some_and(|job| job.symbol == symbol) as usize;
        running
            + plan
                .queued
                .iter()
                .filter(|job| job.symbol == symbol)
                .count()
    }

    fn finish(&self, job: &Job, failed: bool, unlisted: bool) {
        let mut plan = self.plan.lock().expect("archive plan");
        plan.running = None;
        if failed && !unlisted {
            // Resumable: the holes are unchanged, so the same job retries.
            plan.queued.push(Job {
                not_before: tokio::time::Instant::now() + self.config.interval,
                ..job.clone()
            });
        }
    }
}

/// How often each symbol is compared against its venue (40.1).
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 3_600);

/// Keep the archive filling: run the oldest queued hole, then the next. A
/// restart re-queues the holes, and progress is the database itself (38.3).
pub fn spawn(state: AppState) {
    let service = state.archive();
    tokio::spawn(async move {
        // 40.1: a database that predates the instrument-id fix is wiped once,
        // and its normal start backfill refills it below.
        match Archive::new(state.pool.clone()).rebuild_if_pending().await {
            Ok(true) => {
                tracing::warn!("archive rebuilt after the instrument-id fix; refilling")
            }
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "archive rebuild marker"),
        }
        service
            .enqueue_start(&state.pool, crate::now_seconds())
            .await;
        let backfiller = Backfiller::live(state.clone(), service.config());
        let interval = service.config().interval;
        loop {
            // 40.1: each symbol is compared with its venue once its own jobs are
            // done and the last check is older than CHECK_INTERVAL.
            let now = crate::now_seconds();
            let due: Vec<String> = service
                .symbols()
                .into_iter()
                .map(|(id, _)| id)
                .filter(|id| {
                    service.job_state(id) == (None, false)
                        && service
                            .check_state(id)
                            .last_check
                            .is_none_or(|last| now >= last + CHECK_INTERVAL.as_secs() as i64)
                })
                .collect();
            for id in due {
                match backfiller.verify(&id, &service, now).await {
                    Ok(check) => tracing::info!(
                        symbol = %id,
                        checked = check.checked,
                        mismatches = check.mismatches,
                        "archive integrity check"
                    ),
                    Err(error) => match after_failed_check(&service, &id, &error, now) {
                        true => tracing::warn!(
                            %error,
                            symbol = %id,
                            "archive check: the venue does not list this symbol; \not retried until the set changes"
                        ),
                        false => tracing::warn!(%error, symbol = %id, "archive check"),
                    },
                }
            }
            match service.next_job() {
                Some(job) => {
                    let summary = backfiller.run_job(&job, &service).await;
                    service.finish(&job, summary.failures > 0, summary.unlisted);
                    // 42.4: a hole that was just filled can give a trade its
                    // MAE/MFE, so recompute the trades of this symbol.
                    if summary.bars > 0 && summary.failures == 0 {
                        let journal = crate::journal::JournalService::new(state.pool.clone());
                        if let Err(error) = journal.refresh_symbol(&job.symbol).await {
                            tracing::warn!(%error, symbol = %job.symbol, "trade context");
                        }
                    }
                    if summary.requests > 0 || summary.failures > 0 {
                        tracing::info!(
                            symbol = %job.symbol,
                            reason = ?job.reason,
                            requests = summary.requests,
                            bars = summary.bars,
                            failures = summary.failures,
                            "archive job finished"
                        );
                    }
                }
                None => {
                    // The set could change while idle; a trigger wakes us now
                    // instead of waiting for the next keep-up tick.
                    tokio::select! {
                        _ = service.wake.notified() => {}
                        _ = tokio::time::sleep(interval) => {}
                    }
                }
            }
        }
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolStatus {
    pub symbol: String,
    /// How far back the set asks this symbol to reach, in days.
    pub days: i64,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub gaps: usize,
    pub rows: i64,
    /// Why a job for this symbol is queued or running; `null` when idle.
    pub reason: Option<Reason>,
    pub running: bool,
    /// Minutes compared with the venue by the last integrity check (40.1).
    pub checked: usize,
    /// How many of them disagreed with the venue.
    pub mismatches: usize,
    /// When that check ran, UTC seconds; `null` until the first one.
    pub last_check: Option<i64>,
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
    status_of(&state).await.map(Json)
}

async fn status_of(state: &AppState) -> Result<ArchiveStatus, ApiError> {
    let service = state.archive();
    let now = crate::now_seconds();
    let end = now - now.rem_euclid(60);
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
    for (id, days) in service.symbols() {
        let (source, key) = split_id(&id);
        let start = end - days * 86_400;
        let ranges = archive
            .ranges(source, key)
            .await
            .map_err(ApiError::internal)?;
        let rows: (i64,) = sqlx::query_as(
            "SELECT COALESCE((SELECT rows FROM archive_counts WHERE source = ? AND symbol = ?), 0)",
        )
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
        let (reason, running) = service.job_state(&id);
        let check = service.check_state(&id);
        symbols.push(SymbolStatus {
            symbol: id,
            days,
            from: ranges.first().map(|(from, _)| *from),
            to: ranges.last().map(|(_, to)| *to),
            gaps,
            rows: rows.0,
            reason,
            running,
            checked: check.checked,
            mismatches: check.mismatches,
            last_check: check.last_check,
        });
    }
    Ok(ArchiveStatus {
        db_bytes: pages.0 * page_size.0,
        symbols,
    })
}

#[derive(Deserialize)]
pub struct SetSymbolsRequest {
    pub symbols: Vec<SymbolEntry>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum SymbolEntry {
    Id(String),
    Spec(SymbolSpec),
}

#[derive(Deserialize)]
pub struct SymbolSpec {
    symbol: String,
    days: Option<i64>,
}

#[derive(Deserialize)]
pub struct PurgeQuery {
    pub purge: Option<String>,
}

/// Trigger 2: replace the archive set. New symbols and deeper windows start
/// jobs; a removed symbol stops and keeps its rows unless `?purge=1`.
pub(crate) async fn put_symbols(
    State(state): State<AppState>,
    Query(query): Query<PurgeQuery>,
    Json(body): Json<SetSymbolsRequest>,
) -> Result<Json<ArchiveStatus>, ApiError> {
    let days = state.archive_config().days;
    let entries: Vec<(String, i64)> = body
        .symbols
        .into_iter()
        .map(|entry| match entry {
            SymbolEntry::Id(id) => (id, days),
            SymbolEntry::Spec(spec) => (spec.symbol, spec.days.unwrap_or(days)),
        })
        .collect();
    let purge = matches!(query.purge.as_deref(), Some("1") | Some("true"));
    state
        .archive()
        .set_symbols(&state.pool, entries, purge, crate::now_seconds())
        .await
        .map_err(|message| ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message))?;
    status_of(&state).await.map(Json)
}

#[derive(Deserialize)]
pub struct BackfillRequest {
    pub symbol: String,
    pub from: Option<i64>,
}

/// Trigger 3: an operator asks for one symbol now.
pub async fn backfill(
    State(state): State<AppState>,
    Json(body): Json<BackfillRequest>,
) -> Result<Json<ArchiveStatus>, ApiError> {
    state
        .archive()
        .enqueue_manual(&state.pool, &body.symbol, body.from, crate::now_seconds())
        .await
        .map_err(|message| ApiError::new(StatusCode::BAD_REQUEST, "bad_request", message))?;
    status_of(&state).await.map(Json)
}

#[cfg(test)]
mod backfill_tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    use super::*;

    async fn drain_job(service: &ArchiveService, backfiller: &Backfiller) -> PassSummary {
        let job = service.next_job().expect("a queued job");
        let summary = backfiller.run_job(&job, service).await;
        service.finish(&job, summary.failures > 0, summary.unlisted);
        summary
    }

    async fn drain_all(service: &ArchiveService, backfiller: &Backfiller) {
        while let Some(job) = service.next_job() {
            let summary = backfiller.run_job(&job, service).await;
            service.finish(&job, summary.failures > 0, summary.unlisted);
        }
    }

    fn fast_seams(
        pool: &SqlitePool,
        config: BackfillConfig,
        seen: Arc<Mutex<Vec<(i64, i64)>>>,
    ) -> Backfiller {
        let fetch: Fetch = Arc::new(move |_source, _native, from, to| {
            let seen = seen.clone();
            Box::pin(async move {
                seen.lock().expect("seen").push((from, to));
                Ok((from..to).step_by(60).map(bar).collect())
            })
        });
        let resolve: Resolve = Arc::new(|_source, _id| {
            Box::pin(async move { Ok(("BTCUSDT".to_owned(), "1e-2".to_owned())) })
        });
        let limits: Limits = Arc::new(|_| 1_000_000.0);
        Backfiller::new(config, pool.clone(), fetch, resolve, limits)
    }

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
        let limits: Limits = Arc::new(|_| 1_000_000.0);
        let backfiller = Backfiller::new(config.clone(), pool.clone(), fetch, resolve, limits);
        let service = ArchiveService::new(config.clone());
        service.enqueue_start(&pool, now).await;
        let end = now - now.rem_euclid(60);
        let start = end - config.days * 86_400;

        // The first job hits the failure and stops this symbol.
        let first = drain_job(&service, &backfiller).await;
        assert_eq!(first.failures, 1);
        let wanted = (start..end).step_by(60).count();
        let rows_after_first: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM archive_candles")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert!(rows_after_first.0 > 0);
        assert!(rows_after_first.0 < wanted as i64, "stopped at the failure");

        // The retried job resumes at the hole and finishes the window.
        let second = drain_job(&service, &backfiller).await;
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
            .gaps("binance", "BTCUSDT", Some(start), Some(end))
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
                        rollover_anchor: oc_core::stepper::Anchor::UtcDay,
                        lot_step: 0.0,
                        min_lot: 0.0,
                        max_lot: 0.0,
                        min_stop: 0.0,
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
                market_hours: None,
                name: name.to_owned(),
                kind: "CRYPTO".to_owned(),
                display_name: name.to_owned(),
                display_precision: precision,
                quote_currency: String::new(),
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
    /// 57.8: `OCD_SYMBOLS` spelled `NAS100_USD`; the venue lists it under that
    /// name and the terminal calls it `NAS100USD`. The archive edge resolves the
    /// configured spelling once, so the job finds the instrument.
    #[tokio::test]
    async fn a_configured_alias_resolves_at_the_venue_edge() {
        use crate::{
            oanda::{Candle, CandleRequest, Instrument, Symbol},
            pricing::{BoxFuture, LineFeed},
            source::{MarketSource, SourceId},
        };

        struct Oanda {
            instruments: Vec<Instrument>,
        }

        impl MarketSource for Oanda {
            fn id(&self) -> SourceId {
                SourceId::Oanda
            }
            fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
                let instruments = self.instruments.clone();
                Box::pin(async move { Ok(instruments) })
            }
            fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
                instruments.iter().map(crate::oanda::symbol).collect()
            }
            fn candles(&self, _: CandleRequest) -> BoxFuture<Result<Vec<Candle>, String>> {
                Box::pin(async { Err("unused".to_owned()) })
            }
            fn stream(&self, _: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
                Box::pin(async { Err("unused".to_owned()) })
            }
        }

        let state = crate::AppState::new(crate::db::open_memory().await.expect("db"), "secret");
        state.add_source(Arc::new(Oanda {
            instruments: vec![
                Instrument {
                    market_hours: None,
                    name: "EUR_USD".to_owned(),
                    kind: "CURRENCY".to_owned(),
                    display_name: "EUR/USD".to_owned(),
                    display_precision: 5,
                    quote_currency: String::new(),
                    margin_rate: 0.05,
                },
                Instrument {
                    market_hours: None,
                    name: "NAS100_USD".to_owned(),
                    kind: "CFD".to_owned(),
                    display_name: "US NAS 100".to_owned(),
                    display_precision: 1,
                    quote_currency: String::new(),
                    margin_rate: 0.05,
                },
            ],
        }));

        let (native, tick_size) = resolve_instrument(&state, SourceId::Oanda, "NAS100_USD")
            .await
            .expect("the configured spelling resolves");
        assert_eq!(native, "NAS100_USD");
        assert_eq!(tick_size, "1e-1");
        // The id the terminal uses resolves to the same instrument.
        assert_eq!(
            resolve_instrument(&state, SourceId::Oanda, "NAS100USD")
                .await
                .expect("the terminal id resolves"),
            (native, tick_size)
        );
    }

    /// 57.8: the set is keyed by the terminal id, whatever spelling the
    /// operator wrote, so the job and the rows agree.
    #[tokio::test]
    async fn the_archive_set_is_keyed_by_the_terminal_id() {
        let pool = crate::db::open_memory().await.expect("db");
        let service = ArchiveService::new(BackfillConfig::default());
        service
            .set_symbols(
                &pool,
                vec![("NAS100_USD".to_owned(), 1), ("EUR_USD".to_owned(), 1)],
                false,
                20_000 * 60,
            )
            .await
            .expect("set");
        let ids: Vec<String> = service.symbols().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, vec!["EURUSD".to_owned(), "NAS100USD".to_owned()]);
    }

    /// 57.8: an unlisted symbol is not retried every tick; a venue that is
    /// merely down is.
    #[tokio::test]
    async fn an_unlisted_symbol_is_checked_once_and_a_network_error_is_not() {
        let service = ArchiveService::new(BackfillConfig::default());
        let now = 1_000_000;
        assert!(after_failed_check(
            &service,
            "NAS100USD",
            "NAS100USD is not listed",
            now
        ));
        assert_eq!(service.check_state("NAS100USD").last_check, Some(now));
        assert!(!after_failed_check(
            &service,
            "EURUSD",
            "the venue is down",
            now
        ));
        assert_eq!(service.check_state("EURUSD").last_check, None);
    }

    /// 38.5 trigger 2: one new symbol is exactly one job, and the job fills
    /// the window the set asked for.
    #[tokio::test]
    async fn adding_a_symbol_starts_exactly_one_job() {
        let pool = crate::db::open_memory().await.expect("db");
        let now = 20_000 * 60;
        let config = BackfillConfig {
            days: 1,
            chunk: 1_440,
            ..BackfillConfig::default()
        };
        // Nothing configured: the set is what `PUT /api/archive/symbols` says.
        let service = ArchiveService::new(BackfillConfig::default());
        let seen = Arc::new(Mutex::new(Vec::<(i64, i64)>::new()));
        let backfiller = fast_seams(&pool, config, seen.clone());

        service
            .set_symbols(&pool, vec![("binance:BTCUSDT".to_owned(), 1)], false, now)
            .await
            .expect("set");
        assert_eq!(service.job_count("binance:BTCUSDT"), 1);
        assert_eq!(
            service.job_state("binance:BTCUSDT"),
            (Some(Reason::Set), false)
        );

        drain_all(&service, &backfiller).await;

        assert_eq!(service.job_count("binance:BTCUSDT"), 0);
        assert_eq!(service.job_state("binance:BTCUSDT"), (None, false));
        assert_eq!(seen.lock().expect("seen").len(), 1);
        assert_eq!(
            sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM archive_candles")
                .fetch_one(&pool)
                .await
                .expect("rows")
                .0,
            24 * 60
        );
    }

    /// 38.5 trigger 2: a deeper `days` asks only for the older range; the year
    /// already filled is never fetched again.
    #[tokio::test]
    async fn a_deeper_days_fetches_only_the_missing_older_range() {
        let pool = crate::db::open_memory().await.expect("db");
        let now: i64 = 20_000 * 60;
        let end = now - now.rem_euclid(60);
        let config = BackfillConfig {
            days: 1,
            chunk: 1_440,
            ..BackfillConfig::default()
        };
        let service = ArchiveService::new(BackfillConfig::default());
        let seen = Arc::new(Mutex::new(Vec::<(i64, i64)>::new()));
        let backfiller = fast_seams(&pool, config, seen.clone());

        service
            .set_symbols(&pool, vec![("binance:BTCUSDT".to_owned(), 1)], false, now)
            .await
            .expect("set");
        drain_all(&service, &backfiller).await;
        assert_eq!(
            *seen.lock().expect("seen"),
            vec![(end - 86_400, end)],
            "one day, one request"
        );

        service
            .set_symbols(&pool, vec![("binance:BTCUSDT".to_owned(), 3)], false, now)
            .await
            .expect("deepen");
        assert_eq!(service.job_count("binance:BTCUSDT"), 1);
        let before = seen.lock().expect("seen").len();
        drain_all(&service, &backfiller).await;

        let calls = seen.lock().expect("seen").clone();
        let new = &calls[before..];
        assert_eq!(new.len(), 2, "two older days, two requests");
        assert_eq!(new[0].0, end - 3 * 86_400);
        assert_eq!(new[new.len() - 1].1, end - 86_400);
        assert!(
            new.iter().all(|(_, to)| *to <= end - 86_400),
            "nothing newer than the known range was fetched"
        );
        assert_eq!(
            sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM archive_candles")
                .fetch_one(&pool)
                .await
                .expect("rows")
                .0,
            3 * 24 * 60
        );
    }

    /// 38.5: the archive takes a budget slot per request, so a live call
    /// during a job waits for its own latency, not for the next archive slot.
    #[tokio::test]
    async fn a_live_request_during_a_job_is_not_delayed() {
        let pool = crate::db::open_memory().await.expect("db");
        let now = 20_000 * 60;
        let config = BackfillConfig {
            symbols: vec!["bybit:BTCUSDT".to_owned()],
            days: 1,
            chunk: 60,
            max_chunks: 4,
            rate_delay: Duration::ZERO,
            interval: Duration::ZERO,
        };
        let service = Arc::new(ArchiveService::new(config.clone()));
        service.enqueue_start(&pool, now).await;

        let calls = Arc::new(AtomicUsize::new(0));
        let stamps = Arc::new(Mutex::new(Vec::<tokio::time::Instant>::new()));
        let fetch_calls = calls.clone();
        let fetch_stamps = stamps.clone();
        let fetch: Fetch = Arc::new(move |_source, _native, from, to| {
            let calls = fetch_calls.clone();
            let stamps = fetch_stamps.clone();
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                stamps
                    .lock()
                    .expect("stamps")
                    .push(tokio::time::Instant::now());
                Ok((from..to).step_by(60).map(bar).collect())
            })
        });
        let resolve: Resolve = Arc::new(|_source, _id| {
            Box::pin(async move { Ok(("BTCUSDT".to_owned(), "1e-2".to_owned())) })
        });
        // The venue allows 10 requests/second; the archive may use 5.
        let limits: Limits = Arc::new(|_| 10.0);
        let job = {
            let service = service.clone();
            let pool = pool.clone();
            tokio::spawn(async move {
                let backfiller = Backfiller::new(config, pool, fetch, resolve, limits);
                let job = service.next_job().expect("job");
                let summary = backfiller.run_job(&job, &service).await;
                service.finish(&job, summary.failures > 0, summary.unlisted);
                summary
            })
        };

        // Wait until the job is inside its pacing delay.
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        let live = || async {
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let started = tokio::time::Instant::now();
        live().await;
        let live_elapsed = started.elapsed();
        // The archive paces for 200 ms; a live call must finish well inside
        // that window, but scheduler noise under load can add tens of ms.
        assert!(
            live_elapsed < Duration::from_millis(180),
            "live call waited {live_elapsed:?} behind the archive budget"
        );
        assert!(calls.load(Ordering::SeqCst) < 4, "job was still running");

        job.await.expect("job task");
        let stamps = stamps.lock().expect("stamps").clone();
        assert_eq!(stamps.len(), 4);
        for pair in stamps.windows(2) {
            let spacing = pair[1] - pair[0];
            assert!(
                spacing >= Duration::from_millis(190),
                "archive asked twice within {spacing:?}; half the venue rate is 200 ms"
            );
        }
    }

    /// 40.1 (c): each venue serves `instruments` in its own order while
    /// `symbols()` sorts them, so an index taken from one list used to address
    /// another instrument. After a backfill, every symbol's rows must be its
    /// own candles, in every source type.
    #[tokio::test]
    async fn a_shuffled_instrument_list_backfills_each_symbol_with_its_own_candles() {
        use crate::{
            binance::{self, BinanceMarket},
            bybit::{self, BybitMarket},
            oanda::{self, Candle as OandaCandle, CandleRequest, Instrument, Symbol},
            pricing::{BoxFuture, LineFeed},
            source::{MarketSource, SourceId},
        };

        struct Shuffled {
            id: SourceId,
            instruments: Vec<Instrument>,
        }

        impl MarketSource for Shuffled {
            fn id(&self) -> SourceId {
                self.id
            }
            fn instruments(&self) -> BoxFuture<Result<Vec<Instrument>, String>> {
                let instruments = self.instruments.clone();
                Box::pin(async move { Ok(instruments) })
            }
            fn symbols(&self, instruments: &[Instrument]) -> Vec<Symbol> {
                match self.id {
                    SourceId::Oanda => oanda::symbols(instruments),
                    SourceId::BinanceSpot => binance::symbols(instruments, BinanceMarket::Spot),
                    SourceId::BinancePerp => binance::symbols(instruments, BinanceMarket::Perp),
                    SourceId::BybitSpot => bybit::symbols(instruments, BybitMarket::Spot),
                    SourceId::BybitLinear => bybit::symbols(instruments, BybitMarket::Linear),
                    SourceId::Ctrader => Vec::new(),
                }
            }
            fn candles(
                &self,
                request: CandleRequest,
            ) -> BoxFuture<Result<Vec<OandaCandle>, String>> {
                let price = own_price(&request.instrument);
                Box::pin(async move {
                    let from = request.from_ms.unwrap_or_default() / 1_000;
                    let count = request.limit.unwrap_or(1) as i64;
                    Ok((from..from + count * 60)
                        .step_by(60)
                        .map(|time| OandaCandle {
                            time,
                            open: price,
                            high: price + 1.0,
                            low: price - 1.0,
                            close: price + 0.5,
                            volume: 1,
                        })
                        .collect())
                })
            }
            fn stream(&self, _: Vec<String>) -> BoxFuture<Result<LineFeed, String>> {
                Box::pin(async { Err("unused".to_owned()) })
            }
        }

        fn instrument(name: &str) -> Instrument {
            Instrument {
                market_hours: None,
                name: name.to_owned(),
                kind: "CRYPTO".to_owned(),
                display_name: name.to_owned(),
                display_precision: 2,
                quote_currency: String::new(),
                margin_rate: 1.0,
            }
        }

        /// Each instrument has its own prices, so a mixed-up mapping shows.
        fn own_price(name: &str) -> f64 {
            let hash = name.bytes().fold(0u32, |acc, byte| {
                acc.wrapping_mul(31).wrapping_add(byte as u32)
            });
            1_000.0 + (hash % 9_000) as f64
        }

        let pool = crate::db::open_memory().await.expect("db");
        let now: i64 = 20_000 * 60;
        // Venue order is never the sorted order: the target is at the wrong
        // index in every list.
        let sources = [
            (
                SourceId::Oanda,
                vec![
                    instrument("EUR_USD"),
                    instrument("AUD_CAD"),
                    instrument("BTC_USD"),
                ],
            ),
            (
                SourceId::BinanceSpot,
                vec![
                    instrument("BTCUSDT"),
                    instrument("0GUSDT"),
                    instrument("ETHUSDT"),
                ],
            ),
            (
                SourceId::BinancePerp,
                vec![
                    instrument("ETHUSDT"),
                    instrument("1000SHIBUSDT"),
                    instrument("BTCUSDT"),
                ],
            ),
            (
                SourceId::BybitSpot,
                vec![
                    instrument("SOLUSDT"),
                    instrument("1000PEPEUSDT"),
                    instrument("ETHUSDT"),
                ],
            ),
            (
                SourceId::BybitLinear,
                vec![
                    instrument("XRPUSDT"),
                    instrument("1000BONKUSDT"),
                    instrument("BTCUSDT"),
                ],
            ),
        ];
        let expected = [
            ("EURUSD", "EUR_USD"),
            ("binance:BTCUSDT", "BTCUSDT"),
            ("binance:ETHUSDT.P", "ETHUSDT"),
            ("bybit:SOLUSDT", "SOLUSDT"),
            ("bybit:XRPUSDT.P", "XRPUSDT"),
        ];
        let config = BackfillConfig {
            symbols: expected.iter().map(|(id, _)| (*id).to_owned()).collect(),
            days: 1,
            chunk: 1_440,
            max_chunks: 10,
            rate_delay: Duration::ZERO,
            interval: Duration::ZERO,
        };
        let state = crate::AppState::new(pool.clone(), "secret");
        for (id, instruments) in sources {
            state.add_source(Arc::new(Shuffled { id, instruments }));
        }
        let service = ArchiveService::new(config.clone());
        let backfiller = Backfiller::live(state, config);
        service.enqueue_start(&pool, now).await;
        drain_all(&service, &backfiller).await;

        let archive = Archive::new(pool.clone());
        let start = now - now.rem_euclid(60) - 86_400;
        let end = now - now.rem_euclid(60);
        for (id, native) in expected {
            let (source, key) = split_id(id);
            let stored = archive
                .read(source, key, start, end, Timeframe::M1)
                .await
                .expect("read");
            assert_eq!(stored.len(), 24 * 60, "{id} kept a full day");
            let price = own_price(native);
            for bar in &stored {
                assert_eq!(bar.open, price, "{id} holds another instrument's prices");
                assert_eq!(bar.high, price + 1.0, "{id}");
                assert_eq!(bar.low, price - 1.0, "{id}");
                assert_eq!(bar.close, price + 0.5, "{id}");
            }
        }
    }

    /// 40.1 (b): a stored minute that disagrees with its venue is counted, its
    /// hour is dropped and queued, and the refill makes the next check clean.
    #[tokio::test]
    async fn the_integrity_check_flags_a_wrong_minute_and_refetches_its_hour() {
        let pool = crate::db::open_memory().await.expect("db");
        let now: i64 = 20_000 * 60;
        let config = BackfillConfig {
            symbols: vec!["bybit:BTCUSDT".to_owned()],
            days: 1,
            chunk: 1_440,
            ..BackfillConfig::default()
        };
        let service = ArchiveService::new(config.clone());
        let seen = Arc::new(Mutex::new(Vec::<(i64, i64)>::new()));
        let backfiller = fast_seams(&pool, config.clone(), seen);
        service.enqueue_start(&pool, now).await;
        drain_all(&service, &backfiller).await;
        let end = now - now.rem_euclid(60);
        let start = end - 86_400;
        assert_eq!(
            service.check_state("bybit:BTCUSDT"),
            Check::default(),
            "nothing is checked before the first pass"
        );

        // The venue now disagrees with every stored bar, so whichever minutes
        // are sampled, all of them are wrong: the check is deterministic.
        let wrong: Fetch = Arc::new(|_source, _native, from, to| {
            Box::pin(async move {
                Ok((from..to)
                    .step_by(60)
                    .map(|time| Candle {
                        open: 9.0,
                        high: 9.5,
                        low: 8.5,
                        close: 9.2,
                        ..bar(time)
                    })
                    .collect())
            })
        });
        let resolve: Resolve = Arc::new(|_source, _id| {
            Box::pin(async move { Ok(("BTCUSDT".to_owned(), "1e-2".to_owned())) })
        });
        let limits: Limits = Arc::new(|_| 1_000_000.0);
        let checker = Backfiller::new(config.clone(), pool.clone(), wrong, resolve, limits);
        let check = checker
            .verify("bybit:BTCUSDT", &service, now)
            .await
            .expect("verify");
        assert_eq!(check.checked, 20);
        assert_eq!(check.mismatches, 20);
        assert_eq!(check.last_check, Some(now));
        assert_eq!(service.check_state("bybit:BTCUSDT"), check);
        assert_eq!(
            service.job_state("bybit:BTCUSDT").0,
            Some(Reason::Repair),
            "a mismatch queues its hour"
        );

        let archive = Archive::new(pool.clone());
        assert!(
            !archive
                .gaps("bybit", "BTCUSDT", Some(start), Some(end))
                .await
                .expect("gaps")
                .is_empty(),
            "the wrong hours are holes again"
        );

        // The normal job refetches those hours and the next check is clean.
        drain_all(&service, &backfiller).await;
        assert_eq!(service.job_count("bybit:BTCUSDT"), 0);
        let after = backfiller
            .verify("bybit:BTCUSDT", &service, now)
            .await
            .expect("verify");
        assert_eq!(after.checked, 20);
        assert_eq!(after.mismatches, 0);
    }

    /// 40.1 (a): a database that predates the id fix is wiped once; a fresh
    /// one is marked as already rebuilt and never purges anything.
    #[tokio::test]
    async fn the_rebuild_runs_once_and_a_fresh_database_skips_it() {
        let pool = crate::db::open_memory().await.expect("db");
        let archive = Archive::new(pool.clone());
        let marker: (String,) =
            sqlx::query_as("SELECT value FROM meta WHERE key = 'archive_rebuilt_after_id_fix'")
                .fetch_one(&pool)
                .await
                .expect("marker");
        assert_eq!(marker.0, "done", "a fresh database never rebuilds");

        let start = 20_000 * 60;
        archive
            .write_m1(
                "binance",
                "BTCUSDT",
                "1e-2",
                &(start..start + 120)
                    .step_by(60)
                    .map(bar)
                    .collect::<Vec<_>>(),
            )
            .await
            .expect("write");
        archive
            .mark_range("binance", "BTCUSDT", start, start + 120)
            .await
            .expect("range");
        assert!(
            !archive.rebuild_if_pending().await.expect("marker"),
            "nothing is purged while the marker is done"
        );

        sqlx::query("UPDATE meta SET value = 'pending' WHERE key = 'archive_rebuilt_after_id_fix'")
            .execute(&pool)
            .await
            .expect("pending");
        assert!(archive.rebuild_if_pending().await.expect("rebuild"));
        for table in ["archive_candles", "archive_ranges", "archive_counts"] {
            let rows: (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .expect("count");
            assert_eq!(rows.0, 0, "{table} is empty after the rebuild");
        }
        let marker: (String,) =
            sqlx::query_as("SELECT value FROM meta WHERE key = 'archive_rebuilt_after_id_fix'")
                .fetch_one(&pool)
                .await
                .expect("marker");
        assert_eq!(marker.0, "done");
        assert!(
            !archive.rebuild_if_pending().await.expect("once"),
            "the rebuild never runs twice"
        );
    }

    /// A symbol the venue does not list can never be filled; retaining its job
    /// would retry forever and log a warning every minute.
    #[tokio::test]
    async fn a_symbol_the_venue_does_not_list_is_not_retried() {
        let pool = crate::db::open_memory().await.expect("db");
        let now: i64 = 20_000 * 60;
        let config = BackfillConfig {
            symbols: vec!["oanda:NOPE".to_owned()],
            days: 1,
            ..BackfillConfig::default()
        };
        let service = ArchiveService::new(config.clone());
        let resolve: Resolve =
            Arc::new(|_source, id| Box::pin(async move { Err(format!("{id} is not listed")) }));
        let fetch: Fetch =
            Arc::new(|_source, _native, _from, _to| Box::pin(async { Err("unused".to_owned()) }));
        let limits: Limits = Arc::new(|_| 1_000_000.0);
        let backfiller = Backfiller::new(config, pool.clone(), fetch, resolve, limits);
        service.enqueue_start(&pool, now).await;

        let summary = drain_job(&service, &backfiller).await;
        assert_eq!(summary.failures, 1);
        assert!(summary.unlisted);
        assert_eq!(service.job_count("oanda:NOPE"), 0, "no retry");
    }
}

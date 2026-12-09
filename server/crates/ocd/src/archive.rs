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

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::{auth::ApiError, AppState};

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
        None => ("", id),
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
        assert_eq!(split_id("EURUSD"), ("", "EURUSD"));
    }
}

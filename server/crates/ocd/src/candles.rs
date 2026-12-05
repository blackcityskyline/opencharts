//! M1 candle cache for `OCD_SYMBOLS` (docs/BACKEND.md → Market data).
//!
//! The always-on price stream is the source of truth once the server is up:
//! ticks aggregate into an M1 bar, and the bar is written when the next minute
//! starts. On start the last 5000 bars are backfilled from OANDA so a restart
//! or a new device does not open on an empty chart.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::{
    now_seconds,
    oanda::{to_instrument, Candle, CandleRequest, OandaClient},
    pricing::Tick,
    AppState, ServerEvent,
};

const BACKFILL_BARS: usize = 5_000;

/// A closed M1 bar produced by the tick aggregator.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedBar {
    pub instrument: String,
    pub candle: Candle,
}

/// Aggregates ticks into one bar per minute, per instrument.
#[derive(Debug, Default)]
pub struct M1Aggregator {
    current: HashMap<String, Candle>,
}

impl M1Aggregator {
    /// Returns the bar that just closed, if this tick started a new minute.
    pub fn on_tick(&mut self, tick: &Tick) -> Option<ClosedBar> {
        let minute = tick.ts - tick.ts.rem_euclid(60);
        let price = (tick.bid + tick.ask) / 2.0;

        if let Some(bar) = self.current.get_mut(&tick.instrument) {
            if minute < bar.time {
                return None; // late tick from an already written minute
            }
            if minute == bar.time {
                bar.high = bar.high.max(price);
                bar.low = bar.low.min(price);
                bar.close = price;
                bar.volume += 1;
                return None;
            }
            let closed = bar.clone();
            let instrument = tick.instrument.clone();
            self.current.insert(
                instrument.clone(),
                Candle {
                    time: minute,
                    open: price,
                    high: price,
                    low: price,
                    close: price,
                    volume: 1,
                },
            );
            return Some(ClosedBar {
                instrument,
                candle: closed,
            });
        }

        self.current.insert(
            tick.instrument.clone(),
            Candle {
                time: minute,
                open: price,
                high: price,
                low: price,
                close: price,
                volume: 1,
            },
        );
        None
    }
}

pub async fn read(
    pool: &SqlitePool,
    instrument: &str,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: Option<usize>,
) -> Result<Vec<Candle>, sqlx::Error> {
    let limit = limit.unwrap_or(500).clamp(1, 5_000) as i64;
    let rows: Vec<(i64, f64, f64, f64, f64, i64)> = sqlx::query_as(
        "SELECT time, open, high, low, close, volume FROM candles
         WHERE instrument = ?
           AND (? IS NULL OR time * 1000 >= ?)
           AND (? IS NULL OR time * 1000 < ?)
         ORDER BY time DESC LIMIT ?",
    )
    .bind(instrument)
    .bind(from_ms)
    .bind(from_ms)
    .bind(to_ms)
    .bind(to_ms)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut candles: Vec<Candle> = rows
        .into_iter()
        .map(|(time, open, high, low, close, volume)| Candle {
            time,
            open,
            high,
            low,
            close,
            volume,
        })
        .collect();
    candles.reverse(); // oldest first, the adapter contract
    Ok(candles)
}

pub async fn upsert(
    pool: &SqlitePool,
    instrument: &str,
    candles: &[Candle],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for candle in candles {
        sqlx::query(
            "INSERT INTO candles (instrument, time, open, high, low, close, volume)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(instrument, time) DO UPDATE SET
                open = excluded.open, high = excluded.high, low = excluded.low,
                close = excluded.close, volume = excluded.volume",
        )
        .bind(instrument)
        .bind(candle.time)
        .bind(candle.open)
        .bind(candle.high)
        .bind(candle.low)
        .bind(candle.close)
        .bind(candle.volume)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Backfill once, then keep the cache growing from the price stream.
pub fn spawn(client: OandaClient, state: AppState, instruments: Vec<String>) {
    let instruments: Vec<String> = instruments
        .iter()
        .map(|symbol| to_instrument(symbol))
        .collect();
    if instruments.is_empty() {
        return;
    }

    for instrument in &instruments {
        let client = client.clone();
        let state = state.clone();
        let instrument = instrument.clone();
        tokio::spawn(async move {
            let request = CandleRequest {
                symbol: instrument.clone(),
                timeframe: "1m".to_owned(),
                limit: Some(BACKFILL_BARS),
                ..CandleRequest::default()
            };
            match client.candles(&request).await {
                Ok(candles) => {
                    if let Err(error) = upsert(&state.pool, &instrument, &candles).await {
                        tracing::warn!(%error, %instrument, "M1 backfill failed");
                    }
                }
                Err(error) => tracing::warn!(%error, %instrument, "M1 backfill fetch failed"),
            }
        });
    }

    tokio::spawn(append_on_close(state, instruments));
}

async fn append_on_close(state: AppState, instruments: Vec<String>) {
    let mut events = state.subscribe();
    let mut aggregator = M1Aggregator::default();
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        let ServerEvent::Tick {
            instrument,
            bid,
            ask,
            ts,
        } = event
        else {
            continue;
        };
        if !instruments.contains(&instrument) {
            continue;
        }
        let tick = Tick {
            instrument,
            bid,
            ask,
            ts: if ts > 0 { ts } else { now_seconds() },
        };
        if let Some(closed) = aggregator.on_tick(&tick) {
            if let Err(error) = upsert(&state.pool, &closed.instrument, &[closed.candle]).await {
                tracing::warn!(%error, instrument = %closed.instrument, "M1 append failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(instrument: &str, ts: i64, bid: f64, ask: f64) -> Tick {
        Tick {
            instrument: instrument.to_owned(),
            bid,
            ask,
            ts,
        }
    }

    #[test]
    fn a_bar_closes_when_the_next_minute_starts() {
        let mut aggregator = M1Aggregator::default();
        assert_eq!(aggregator.on_tick(&tick("EUR_USD", 100, 1.0, 1.2)), None);
        assert_eq!(aggregator.on_tick(&tick("EUR_USD", 110, 1.4, 1.6)), None);

        let closed = aggregator
            .on_tick(&tick("EUR_USD", 180, 2.0, 2.2))
            .expect("closed");
        assert_eq!(closed.instrument, "EUR_USD");
        assert_eq!(
            closed.candle,
            Candle {
                time: 60,
                open: 1.1,
                high: 1.5,
                low: 1.1,
                close: 1.5,
                volume: 2,
            }
        );

        // The new minute starts on this tick.
        let next = aggregator
            .on_tick(&tick("EUR_USD", 240, 2.0, 2.0))
            .expect("closed");
        assert_eq!(next.candle.time, 180);
        assert_eq!(next.candle.volume, 1);
    }

    #[test]
    fn late_ticks_do_not_rewrite_a_closed_bar() {
        let mut aggregator = M1Aggregator::default();
        aggregator.on_tick(&tick("EUR_USD", 120, 1.0, 1.0));
        assert!(aggregator.on_tick(&tick("EUR_USD", 60, 9.0, 9.0)).is_none());
    }
}

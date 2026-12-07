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
    oanda::{Candle, CandleRequest, OandaClient},
    pricing::{LinkState, Tick},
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

/// The cache answers a request only when it has the whole window, not just
/// some rows: a partial answer would render a chart with holes and the client
/// would never ask again (it thinks the cache is authoritative).
pub fn covers(
    cached: &[Candle],
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: Option<usize>,
    now: i64,
) -> bool {
    let Some(last) = cached.last() else {
        return false;
    };
    let limit = limit.unwrap_or(500).clamp(1, 5_000);
    // The bar that starts at the `to` minute is still forming on OANDA and is
    // never stored, so the newest bar the cache can have is the one before it.
    let expected_newest = |to_ms: i64| to_ms.div_euclid(60_000) * 60 - 60;
    if last.time < expected_newest(to_ms.unwrap_or(now * 1_000)) {
        return false;
    }
    match from_ms {
        Some(from) => cached[0].time * 1_000 <= from,
        None => cached.len() >= limit,
    }
}

/// Newest cached bar, in seconds. `None` before the first backfill.
pub async fn last_time(pool: &SqlitePool, instrument: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT MAX(time) FROM candles WHERE instrument = ?")
        .bind(instrument)
        .fetch_one(pool)
        .await
}

/// The bars missed while the stream was down: start one minute after the last
/// stored bar, never beyond `now`. `from` with `count` only — sending `from`
/// and `to` together makes OANDA reject a window wider than the count.
pub fn gap_request(instrument: &str, last: Option<i64>, now: i64) -> Option<CandleRequest> {
    let from = last?.saturating_add(60);
    if from >= now {
        return None;
    }
    Some(CandleRequest {
        instrument: instrument.to_owned(),
        timeframe: "1m".to_owned(),
        limit: Some(((now - from) / 60).clamp(1, 5_000) as usize),
        from_ms: Some(from * 1_000),
        to_ms: None,
    })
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
pub fn spawn(client: OandaClient, state: AppState, symbols: Vec<String>) {
    if symbols.is_empty() {
        return;
    }
    tokio::spawn(async move {
        // The OANDA list is fetched in the background at startup. Wait for
        // *that* list, not any venue's: a fast Binance reply used to look like
        // readiness and the task exited for good (26.2).
        while !state.interest().has_source(crate::source::SourceId::Oanda) {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let instruments: Vec<String> = symbols
            .iter()
            .filter_map(|symbol| state.interest().instrument(symbol))
            .collect();
        if instruments.is_empty() {
            return;
        }
        run(client, state, instruments).await;
    });
}

async fn run(client: OandaClient, state: AppState, instruments: Vec<String>) {
    for instrument in &instruments {
        let client = client.clone();
        let state = state.clone();
        let instrument = instrument.clone();
        tokio::spawn(async move {
            let request = CandleRequest {
                instrument: instrument.clone(),
                timeframe: "1m".to_owned(),
                limit: Some(BACKFILL_BARS),
                ..CandleRequest::default()
            };
            match client.complete_candles(&request).await {
                Ok(candles) => {
                    if let Err(error) = upsert(&state.pool, &instrument, &candles).await {
                        tracing::warn!(%error, %instrument, "M1 backfill failed");
                    }
                }
                Err(error) => tracing::warn!(%error, %instrument, "M1 backfill fetch failed"),
            }
        });
    }

    tokio::spawn(append_on_close(client, state, instruments));
}

/// After a reconnect the stream missed an unknown number of minutes; refill
/// them from OANDA so the cache has no hole, then let ticks take over again.
async fn backfill_gaps(client: OandaClient, state: AppState, instruments: Vec<String>) {
    for instrument in instruments {
        let last = match last_time(&state.pool, &instrument).await {
            Ok(last) => last,
            Err(error) => {
                tracing::warn!(%error, %instrument, "M1 gap: cache read failed");
                continue;
            }
        };
        let Some(request) = gap_request(&instrument, last, now_seconds()) else {
            continue;
        };
        match client.complete_candles(&request).await {
            Ok(candles) => {
                if let Err(error) = upsert(&state.pool, &instrument, &candles).await {
                    tracing::warn!(%error, %instrument, "M1 gap backfill failed");
                }
            }
            Err(error) => tracing::warn!(%error, %instrument, "M1 gap fetch failed"),
        }
    }
}

async fn append_on_close(client: OandaClient, state: AppState, instruments: Vec<String>) {
    let mut events = state.subscribe();
    let mut ticks = state.ticks().subscribe();
    let mut aggregator = M1Aggregator::default();
    // Ticks carry terminal ids (`EURUSD`), the cache uses OANDA's spelling
    // (`EUR_USD`): map one to the other once.
    let wanted: std::collections::HashMap<String, String> = instruments
        .iter()
        .filter_map(|native| {
            state
                .interest()
                .id_of(native)
                .map(|id| (id, native.clone()))
        })
        .collect();
    loop {
        tokio::select! {
            event = events.recv() => {
                let event = match event {
                    Ok(event) => event,
                    // Only kv/state/alert are on this channel; a minute of
                    // history is refilled by `backfill_gaps` anyway.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                if matches!(
                    &event,
                    ServerEvent::State { sources }
                        if sources.iter().any(|(id, state)| {
                            *id == crate::source::SourceId::Oanda
                                && *state == LinkState::Connected
                        })
                ) {
                    tokio::spawn(backfill_gaps(
                        client.clone(),
                        state.clone(),
                        instruments.clone(),
                    ));
                }
            }
            // Conflated: read the newest tick of each cached symbol. A lost
            // intermediate tick can only cost an M1 wick, and the bar cache is
            // backfilled from OANDA on every reconnect.
            changed = ticks.changed() => {
                if changed.is_err() {
                    return;
                }
                for (id, native) in &wanted {
                    let Some(tick) = state.ticks().latest(id) else {
                        continue;
                    };
                    let tick = Tick {
                        instrument: native.clone(),
                        bid: tick.bid,
                        ask: tick.ask,
                        ts: if tick.ts > 0 { tick.ts } else { now_seconds() },
                    };
                    if let Some(closed) = aggregator.on_tick(&tick) {
                        if let Err(error) =
                            upsert(&state.pool, &closed.instrument, &[closed.candle]).await
                        {
                            tracing::warn!(%error, instrument = %closed.instrument, "M1 append failed");
                        }
                    }
                }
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

    fn bar(time: i64) -> Candle {
        Candle {
            time,
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 1,
        }
    }

    #[test]
    fn a_partial_window_is_not_served_from_the_cache() {
        let cached = vec![bar(60), bar(120)];

        assert!(covers(&cached, Some(60_000), Some(180_000), None, 180));
        // Starts before the first cached bar.
        assert!(!covers(&cached, Some(0), Some(180_000), None, 180));
        // The `to` window needs the bar at 180, which the cache does not have.
        assert!(!covers(&cached, Some(60_000), Some(240_000), None, 180));
        // No bounds: the cache must at least hold the requested count.
        assert!(!covers(&cached, None, None, Some(3), 180));
        assert!(covers(&cached, None, None, Some(2), 180));
    }

    #[test]
    fn gap_backfill_asks_only_for_the_missing_minutes() {
        let request = gap_request("EUR_USD", Some(120), 420).expect("gap");
        assert_eq!(request.from_ms, Some(180_000));
        assert_eq!(request.to_ms, None);
        assert_eq!(request.limit, Some(4));

        assert!(gap_request("EUR_USD", None, 420).is_none());
        assert!(gap_request("EUR_USD", Some(420), 420).is_none());
    }

    #[test]
    fn late_ticks_do_not_rewrite_a_closed_bar() {
        let mut aggregator = M1Aggregator::default();
        aggregator.on_tick(&tick("EUR_USD", 120, 1.0, 1.0));
        assert!(aggregator.on_tick(&tick("EUR_USD", 60, 9.0, 9.0)).is_none());
    }
}

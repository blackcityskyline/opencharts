//! M1 candle cache for `OCD_SYMBOLS` (docs/BACKEND.md → Market data).
//!
//! The always-on price stream is the source of truth once the server is up:
//! ticks aggregate into an M1 bar, and the bar is written when the next minute
//! starts. On start the last 5000 bars are backfilled from OANDA so a restart
//! or a new device does not open on an empty chart.

use sqlx::SqlitePool;

use crate::{
    now_seconds,
    oanda::{Candle, CandleRequest, OandaClient},
    pricing::{LinkState, Tick},
    AppState, ServerEvent,
};

pub use oc_core::candles::{covers, gap_request, ClosedBar, M1Aggregator};

const BACKFILL_BARS: usize = 5_000;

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

/// Newest cached bar, in seconds. `None` before the first backfill.
pub async fn last_time(pool: &SqlitePool, instrument: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT MAX(time) FROM candles WHERE instrument = ?")
        .bind(instrument)
        .fetch_one(pool)
        .await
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

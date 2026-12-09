//! Paper trading accounts (docs/ROADMAP.md → 44.2).
//!
//! A `PaperBroker` is plain data, so sqlite is the source of truth and this
//! module keeps the live copy. Every broker is fed the newest tick of the
//! symbols it holds; a fill or a stop hit becomes a journal trade (42.2) and a
//! `trade` event on `/ws`. The in-memory map only saves a parse per request:
//! restarting the process restores from `paper_broker`, idempotency table
//! included.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use oc_core::{
    broker::{BrokerAdapter, BrokerEvent, PaperBroker},
    journal::SymbolSpec,
};
use tokio::sync::Mutex;

use crate::{auth::ApiError, broker::BrokerStore, journal::JournalService, AppState, ServerEvent};

/// Loaded brokers, one async lock per account so two tabs cannot race a fill.
#[derive(Clone, Default)]
pub struct PaperDesk {
    inner: Arc<Mutex<HashMap<String, Arc<Mutex<PaperBroker>>>>>,
}

impl PaperDesk {
    /// The broker of one account, loaded from sqlite on first use.
    pub async fn broker(
        &self,
        store: &BrokerStore,
        id: &str,
    ) -> Result<Arc<Mutex<PaperBroker>>, ApiError> {
        let mut map = self.inner.lock().await;
        if let Some(cell) = map.get(id) {
            return Ok(cell.clone());
        }
        let broker = store
            .load(id)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| {
                ApiError::new(
                    axum::http::StatusCode::NOT_FOUND,
                    "not_found",
                    "no paper broker for this account",
                )
            })?;
        let cell = Arc::new(Mutex::new(broker));
        map.insert(id.to_owned(), cell.clone());
        Ok(cell)
    }

    pub async fn insert(&self, id: &str, broker: PaperBroker) {
        self.inner
            .lock()
            .await
            .insert(id.to_owned(), Arc::new(Mutex::new(broker)));
    }

    async fn all(&self) -> Vec<(String, Arc<Mutex<PaperBroker>>)> {
        self.inner
            .lock()
            .await
            .iter()
            .map(|(id, cell)| (id.clone(), cell.clone()))
            .collect()
    }
}

/// The contract spec a paper order is valued with: the tester override first,
/// then the instrument list `/api/symbols` is built from.
pub fn symbol_spec(state: &AppState, symbol: &str) -> Option<SymbolSpec> {
    if let Some(spec) = state.symbol_spec(symbol) {
        return Some(spec);
    }
    let (source_id, _) = state.interest().source_of(symbol)?;
    let source = state.source(source_id)?;
    let instruments = state.interest().cached_instruments(source_id)?;
    source
        .symbols(&instruments)
        .into_iter()
        .find(|candidate| candidate.id == symbol)
        .map(|found| SymbolSpec {
            tick_size: found.tick_size,
            tick_value: found.tick_value,
            contract_size: found.contract_size,
        })
}

fn symbols_of(broker: &PaperBroker, account: &str) -> Vec<String> {
    let mut symbols: Vec<String> = broker
        .positions(account)
        .into_iter()
        .map(|position| position.symbol)
        .chain(broker.orders(account).into_iter().map(|order| order.symbol))
        .collect();
    symbols.sort();
    symbols.dedup();
    symbols
}

/// Journal every event and announce it on the `trade` channel. A journal
/// failure is logged, never allowed to hide a fill from the client.
pub async fn deliver(
    state: &AppState,
    account: &str,
    broker: &PaperBroker,
    events: &[BrokerEvent],
) -> usize {
    if events.is_empty() {
        return 0;
    }
    let mut journal = JournalService::new(state.pool.clone());
    for symbol in symbols_of(broker, account) {
        if let Some(spec) = symbol_spec(state, &symbol) {
            journal.set_spec(&symbol, spec);
        }
    }
    let written = match journal.ingest_events(account, events).await {
        Ok(written) => written,
        Err(error) => {
            tracing::warn!(%account, %error, "paper events could not join the journal");
            0
        }
    };
    for event in events {
        state.announce(ServerEvent::Trade {
            account: account.to_owned(),
            event: serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
        });
    }
    written
}

/// One quote for every loaded paper account. Saves only when an event fired:
/// a quote is ephemeral, and rewriting the whole book per tick would be disk
/// churn for nothing.
pub async fn tick(state: &AppState, symbol: &str, bid: f64, ask: f64, ts: i64) {
    let store = BrokerStore::new(state.pool.clone());
    for (id, cell) in state.paper().all().await {
        let (events, snapshot) = {
            let mut broker = cell.lock().await;
            if let Some(spec) = symbol_spec(state, symbol) {
                broker.set_symbol_spec(symbol, spec);
            }
            broker.set_time(ts);
            broker.on_tick(symbol, bid, ask);
            (broker.events(), broker.clone())
        };
        if events.is_empty() {
            continue;
        }
        if let Err(error) = store.save(&id, &snapshot).await {
            tracing::warn!(%id, %error, "paper broker save failed");
            continue;
        }
        deliver(state, &id, &snapshot, &events).await;
    }
    // The plan manager sees the same tick after the broker's own stops.
    crate::manager::tick(state, symbol, bid, ask, ts).await;
}

/// Feed paper accounts from the tick bus until the process exits.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let store = BrokerStore::new(state.pool.clone());
        match sqlx::query_scalar::<_, String>("SELECT id FROM paper_broker")
            .fetch_all(&state.pool)
            .await
        {
            Ok(ids) => {
                for id in ids {
                    if state.paper().broker(&store, &id).await.is_err() {
                        tracing::warn!(%id, "paper broker could not load");
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "paper brokers could not be listed"),
        }
        let mut ticks = state.ticks().subscribe();
        loop {
            if ticks.changed().await.is_err() {
                return;
            }
            // ponytail: a full scan per tick; a filter index if paper accounts
            // ever number in the hundreds.
            let mut symbols = HashSet::new();
            for (id, cell) in state.paper().all().await {
                let broker = cell.lock().await;
                symbols.extend(symbols_of(&broker, &id));
            }
            for symbol in symbols {
                if let Some(quote) = state.ticks().latest(&symbol) {
                    tick(&state, &quote.instrument, quote.bid, quote.ask, quote.ts).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc_core::broker::{BrokerAdapter, OrderIntent, OrderType, Side};

    #[tokio::test]
    async fn a_stop_hit_persists_and_emits_one_trade_event() {
        let state = crate::AppState::new(crate::db::open_memory().await.expect("db"), "secret")
            .with_symbol_spec(
                "EURUSD",
                SymbolSpec {
                    tick_size: 0.0001,
                    tick_value: 10.0,
                    contract_size: 100_000.0,
                },
            );
        let store = BrokerStore::new(state.pool.clone());
        let mut broker = PaperBroker::hedging("paper-1", "Paper", 10_000.0);
        broker.on_tick("EURUSD", 1.1, 1.1001);
        broker
            .place(
                "paper-1",
                &OrderIntent {
                    symbol: "EURUSD".into(),
                    side: Side::Buy,
                    kind: OrderType::Market,
                    lots: 1.0,
                    price: None,
                    stop: Some(1.095),
                    take: None,
                },
                "k",
            )
            .expect("fill");
        store.save("paper-1", &broker).await.expect("save");
        state.paper().insert("paper-1", broker).await;

        let mut events = state.subscribe();
        tick(&state, "EURUSD", 1.094, 1.0942, 10).await;

        // The persisted book lost the position; the journal has the closed trade.
        let restored = store.load("paper-1").await.expect("load").expect("row");
        assert!(restored.positions("paper-1").is_empty());
        let status: String =
            sqlx::query_scalar("SELECT status FROM trades WHERE account_id = 'paper-1'")
                .fetch_one(&state.pool)
                .await
                .expect("journal trade");
        assert_eq!(status, "closed");
        let event = events.try_recv().expect("trade event");
        assert!(matches!(event, ServerEvent::Trade { .. }));
    }
}

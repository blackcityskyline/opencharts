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
    journal::{SwapProfile, SymbolSpec},
};
use tokio::sync::Mutex;

use crate::{
    auth::ApiError, broker::BrokerStore, journal::JournalService, now_seconds, source::SourceId,
    AppState, ServerEvent,
};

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
        let mut broker = store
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
        // The cost model and leverage are account settings (52.1), so the row
        // is the source of truth and the snapshot only carries the last copy.
        let settings: Option<(String, f64)> =
            sqlx::query_as("SELECT cost_model, leverage FROM accounts WHERE id = ?")
                .bind(id)
                .fetch_optional(&store.pool)
                .await
                .map_err(ApiError::internal)?;
        if let Some((costs, leverage)) = settings {
            broker.set_leverage(leverage);
            match serde_json::from_str(&costs) {
                Ok(costs) => broker.set_costs(costs),
                // A broken cost model must be loud: defaulting it is a money
                // setting quietly turning into free fills.
                Err(error) => {
                    tracing::error!(%id, %error, "the cost model could not be read; fills are free")
                }
            }
        }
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

    /// Drop a cell whose account no longer exists (a create rolled back by the
    /// lab quota, 52.6): the id is never reused, so the cell would only leak.
    pub async fn forget(&self, id: &str) {
        self.inner.lock().await.remove(id);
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
            swap: Some(swap_profile_for(
                &found.category,
                source_id.venue(),
                &found.id,
            )),
        })
}

/// The swap profile of one instrument: the 56.4a anchor from its category,
/// the triple day and weekend rule from its cost class (56.15).
fn swap_profile_for(category: &str, venue: &str, symbol: &str) -> SwapProfile {
    SwapProfile::for_symbol(
        category,
        Some(venue),
        Some(oc_core::costs::class_of(symbol)),
    )
}

/// The venue's own lot grid for a symbol (57.3), from the same instrument list
/// `/api/symbols` is built from. A symbol the venue said nothing about keeps
/// the terminal's default.
pub fn lot_rules(state: &AppState, symbol: &str) -> oc_core::sizing::LotRules {
    state
        .interest()
        .source_of(symbol)
        .and_then(|(source_id, _)| {
            let source = state.source(source_id)?;
            let instruments = state.interest().cached_instruments(source_id)?;
            source
                .symbols(&instruments)
                .into_iter()
                .find(|candidate| candidate.id == symbol)
        })
        .map_or_else(
            || oc_core::sizing::LotRules::default().resolved(),
            |found| found.lot_rules(),
        )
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

/// Teach the broker the venue's own quote currency and trading hours for
/// every fetched instrument (70.16, 70.23). The ticker suffix is a guess;
/// `USOIL` has none, and a symbol without venue hours is treated as open.
pub(crate) fn learn_quotes(state: &AppState, broker: &mut PaperBroker) {
    for source in [SourceId::Oanda, SourceId::Ctrader] {
        let Some(instruments) = state.interest().cached_instruments(source) else {
            continue;
        };
        for instrument in instruments {
            let symbol = if source == SourceId::Oanda {
                crate::oanda::from_instrument(&instrument.name)
            } else {
                instrument.name.replace(['/', ' '], "").to_ascii_uppercase()
            };
            broker.set_quote_currency(&symbol, &instrument.quote_currency);
            if let Some(hours) = instrument.market_hours.clone() {
                broker.set_market_hours(&symbol, hours);
            }
        }
    }
}

/// Feed the broker the live quotes of the pairs that convert its book into the
/// account currency. The tick loop only visits symbols the book holds, so a
/// GBPUSD quote would otherwise never reach a USD account holding EURGBP.
/// `extra` is the symbol an order is about before it is placed.
pub(crate) fn feed_conversions(
    state: &AppState,
    broker: &mut PaperBroker,
    account: &str,
    extra: &[String],
    conversion_ttl: i64,
) {
    broker.set_conversion_ttl(conversion_ttl);
    learn_quotes(state, broker);
    let mut wanted: HashSet<String> = HashSet::new();
    for symbol in symbols_of(broker, account).iter().chain(extra.iter()) {
        wanted.extend(broker.conversion_pairs(symbol));
    }
    if wanted.is_empty() {
        return;
    }
    // The stream subscribes to the base set, not to the book: without this a
    // converter no tab watches is never quoted (70.16).
    state.interest().ensure_base(wanted.iter().cloned());
    for key in state.ticks().symbols() {
        let canonical = oc_core::costs::base_id(&key).replace('_', "");
        if !wanted.contains(&canonical) {
            continue;
        }
        if let Some(quote) = state.ticks().latest(&key) {
            broker.on_tick_at(&key, quote.bid, quote.ask, quote.ts);
        }
    }
}

/// Journal every event and announce it on the `trade` channel. A journal
/// failure is logged, never allowed to hide a fill from the client.
pub async fn deliver(
    state: &AppState,
    account: &str,
    broker: &PaperBroker,
    events: &[BrokerEvent],
) -> usize {
    let mut specs = HashMap::new();
    for symbol in symbols_of(broker, account) {
        if let Some(spec) = symbol_spec(state, &symbol) {
            specs.insert(symbol, spec);
        }
    }
    let written = deliver_specs(
        state,
        account,
        &specs,
        broker.balance(account),
        events,
        "paper",
    )
    .await;
    // 78.2: keep the order/position's stop and take on the journal trade so
    // the Lab history and chart can draw the real levels and R.
    if events
        .iter()
        .any(|event| matches!(event, BrokerEvent::Filled { .. }))
    {
        let mut journal = JournalService::new(state.pool.clone());
        for (symbol, spec) in &specs {
            journal.set_spec(symbol, *spec);
        }
        for event in events {
            let BrokerEvent::Filled {
                order_id,
                position_id: Some(position_id),
                ..
            } = event
            else {
                continue;
            };
            let (stop, take) = broker
                .positions(account)
                .into_iter()
                .find(|position| &position.id == position_id)
                .map(|position| (position.stop, position.take))
                .or_else(|| {
                    broker
                        .orders(account)
                        .into_iter()
                        .find(|order| &order.id == order_id)
                        .map(|order| (order.stop, order.take))
                })
                .unwrap_or((None, None));
            if let Err(error) = journal
                .set_protection(account, position_id, stop, take)
                .await
            {
                tracing::warn!(%account, %error, "trade protection levels could not be stored");
            }
        }
    }
    written
}

/// The same delivery for any adapter (72.1): the caller brings the contract
/// specs its venue supplied and the book's balance; no paper state is read or
/// written.
pub async fn deliver_specs(
    state: &AppState,
    account: &str,
    specs: &HashMap<String, SymbolSpec>,
    balance: Option<oc_core::broker::Balance>,
    events: &[BrokerEvent],
    source: &str,
) -> usize {
    let mut journal = JournalService::new(state.pool.clone());
    for (symbol, spec) in specs {
        journal.set_spec(symbol, *spec);
    }
    let written = if events.is_empty() {
        0
    } else {
        match journal.ingest_events(account, events).await {
            Ok(written) => written,
            Err(error) => {
                tracing::warn!(%account, %error, source, "broker events could not join the journal");
                0
            }
        }
    };
    // 52.2: the book after this call, as a point of the curve. `close` wins
    // when one call both filled and closed, because the snapshot is the end.
    // 72.1 review: an empty event list still carries a fresh balance, so it is
    // recorded as a sample rather than silently skipped.
    let at = events.iter().rev().find_map(|event| match event {
        BrokerEvent::Filled { ts, .. } | BrokerEvent::Closed { ts, .. } => Some(*ts),
        _ => None,
    });
    let closes = events
        .iter()
        .any(|event| matches!(event, BrokerEvent::Closed { .. }));
    if let Some(balance) = balance {
        if let Some(ts) = at {
            record(
                state,
                account,
                if closes { "close" } else { "fill" },
                balance.balance,
                balance.equity,
                ts,
            )
            .await;
        } else {
            record(
                state,
                account,
                "sample",
                balance.balance,
                balance.equity,
                now_seconds(),
            )
            .await;
        }
    }
    let user_id: i64 =
        sqlx::query_scalar::<_, Option<i64>>("SELECT user_id FROM accounts WHERE id = ?")
            .bind(account)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .flatten()
            .unwrap_or(0);
    for event in events {
        state.announce(ServerEvent::Trade {
            account: account.to_owned(),
            event: serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
            user_id,
        });
    }
    written
}

/// One row of the equity record for one call, or a sample. A duplicate
/// `(account, ts, kind)` is ignored, so a restart or a double tick cannot
/// duplicate a point.
pub(crate) async fn record(
    state: &AppState,
    account: &str,
    kind: &str,
    balance: f64,
    equity: f64,
    ts: i64,
) {
    // The period a point belongs to is the one open at its own timestamp, not
    // today's: a close that happened before a reset stays in the old period.
    let period: i64 = match sqlx::query_scalar(
        "SELECT COALESCE((SELECT period FROM lab_equity \
          WHERE account_id = ? AND kind = 'reset' AND ts <= ? \
          ORDER BY ts DESC, id DESC LIMIT 1), 0)",
    )
    .bind(account)
    .bind(ts)
    .fetch_one(&state.pool)
    .await
    {
        Ok(period) => period,
        Err(error) => {
            tracing::warn!(%account, %error, "lab period could not be read");
            return;
        }
    };
    // One sample per (account, second); a movement is never deduped, because
    // two deposits in one second are two movements.
    let insert = if kind == "sample" {
        "INSERT OR IGNORE INTO lab_equity (account_id, ts, period, kind, balance, equity) \
         VALUES (?, ?, ?, ?, ?, ?)"
    } else {
        "INSERT INTO lab_equity (account_id, ts, period, kind, balance, equity) \
         VALUES (?, ?, ?, ?, ?, ?)"
    };
    match sqlx::query(insert)
        .bind(account)
        .bind(ts)
        .bind(period)
        .bind(kind)
        .bind(balance)
        .bind(equity)
        .execute(&state.pool)
        .await
    {
        Ok(done) if done.rows_affected() > 0 => {
            state.resource_changed(crate::mcp_resources::equity_uri(account));
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(%account, %error, "lab equity row could not be written"),
    }
}

/// The record's second hand: one `sample` row per open account per minute,
/// driven by the task `spawn` starts (and directly by tests).
pub const SAMPLE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

pub async fn sample_at(state: &AppState, now: i64) {
    let conversion_ttl = crate::liveness::conversion_ttl(state).await;
    let store = BrokerStore::new(state.pool.clone());
    let ids: Vec<String> = match sqlx::query_scalar("SELECT id FROM paper_broker")
        .fetch_all(&state.pool)
        .await
    {
        Ok(ids) => ids,
        Err(error) => {
            tracing::warn!(%error, "paper accounts could not be listed for a sample");
            return;
        }
    };
    let replaying: HashSet<String> =
        sqlx::query_scalar("SELECT DISTINCT account_id FROM replay_sessions WHERE status = 'active'")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
    for id in ids {
        if replaying.contains(&id) {
            continue;
        }
        let Ok(cell) = state.paper().broker(&store, &id).await else {
            continue;
        };
        let mut broker = cell.lock().await;
        broker.set_freshness_time(now);
        broker.set_conversion_ttl(conversion_ttl);
        // ponytail: a flat account writes no sample; the record of a closed
        // position is its own close row.
        if broker.positions(&id).is_empty() {
            continue;
        }
        if let Some(balance) = broker.balance(&id) {
            record(state, &id, "sample", balance.balance, balance.equity, now).await;
        }
    }
}

/// One quote for every loaded paper account. Saves only when an event fired:
/// a quote is ephemeral, and rewriting the whole book per tick would be disk
/// churn for nothing.
pub async fn tick(state: &AppState, symbol: &str, bid: f64, ask: f64, ts: i64) {
    let conversion_ttl = crate::liveness::conversion_ttl(state).await;
    let store = BrokerStore::new(state.pool.clone());
    // 78.2: an account inside a replay session is driven by its revealed bars,
    // not the live tick bus.
    let replaying: HashSet<String> =
        sqlx::query_scalar("SELECT DISTINCT account_id FROM replay_sessions WHERE status = 'active'")
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
    for (id, cell) in state.paper().all().await {
        if replaying.contains(&id) {
            continue;
        }
        let (events, snapshot) = {
            let mut broker = cell.lock().await;
            if let Some(spec) = symbol_spec(state, symbol) {
                broker.set_symbol_spec(symbol, spec);
            }
            feed_conversions(state, &mut broker, &id, &[], conversion_ttl);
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
        // 52.2: the sample clock runs beside the tick loop, so a quiet market
        // still records equity once a minute.
        let mut sample = tokio::time::interval(SAMPLE_EVERY);
        sample.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                changed = ticks.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    // ponytail: a full scan per tick; a filter index if paper
                    // accounts ever number in the hundreds.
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
                _ = sample.tick() => {
                    sample_at(&state, now_seconds()).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc_core::broker::{BrokerAdapter, OrderIntent, OrderType, Side};
    use oc_core::journal::TripleDay;
    use oc_core::stepper::Anchor;

    /// ROADMAP 56.15: the production spec takes each symbol's own class —
    /// metals triple on Wednesday like forex, an index on Friday at its 17:00
    /// calendar anchor, crypto charges every day with no triple.
    #[test]
    fn every_instrument_class_gets_its_own_swap_profile() {
        assert_eq!(
            swap_profile_for("METALS", "oanda", "XAU_USD"),
            SwapProfile::FOREX
        );
        let index = swap_profile_for("INDICES", "oanda", "NAS100_USD");
        assert_eq!(index.triple_day, TripleDay::Friday);
        assert_eq!(index.rollover_anchor, Anchor::CalendarDay);
        assert_eq!(
            swap_profile_for("CRYPTO", "binance", "BTCUSDT"),
            SwapProfile::CRYPTO
        );
    }

    #[tokio::test]
    async fn a_stop_hit_persists_and_emits_one_trade_event() {
        let state = crate::AppState::new(crate::db::open_memory().await.expect("db"), "secret")
            .with_symbol_spec(
                "EURUSD",
                SymbolSpec {
                    tick_size: 0.0001,
                    tick_value: 10.0,
                    contract_size: 100_000.0,
                    swap: None,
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

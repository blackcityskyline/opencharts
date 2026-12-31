//! A test-only broker adapter for the browser end-to-end build
//! (docs/ROADMAP.md → 77.1). Off unless `OCD_FIXTURE_BROKER=1`; `main` is the
//! only place that reads the environment and installs it through the adapter
//! factory seam.

use oc_core::broker::{
    Account, AccountingMode, Balance, BrokerAdapter, BrokerError, BrokerEvent, Capabilities, Deal,
    Order, OrderIntent, OrderPatch, PaperBroker, PartClose, PlaceAck, Position, UnknownResolution,
};

/// Wraps the in-memory paper broker as a non-paper venue adapter, with a
/// deterministic quote for each fixture symbol so market orders fill.
pub struct FixtureBroker {
    inner: PaperBroker,
}

impl FixtureBroker {
    pub fn new(_credential: &str) -> Self {
        Self {
            inner: PaperBroker::new(
                AccountingMode::Hedging,
                "fixture-venue",
                "Fixture broker",
                10_000.0,
            ),
        }
    }

    fn quote(&mut self, symbol: &str) -> (f64, f64) {
        let (bid, ask) = match symbol.rsplit(':').next().unwrap_or(symbol) {
            "BTCUSD" | "BTC_USD" => (50_000.0, 50_010.0),
            "GBPUSD" | "GBP_USD" => (1.270_0, 1.270_2),
            _ => (1.100_0, 1.100_2),
        };
        let now = crate::now_seconds();
        self.inner.on_tick_at(symbol, bid, ask, now);
        self.inner.set_time(now);
        self.inner.set_freshness_time(now);
        (bid, ask)
    }
}

impl BrokerAdapter for FixtureBroker {
    fn simulated(&self) -> bool {
        true
    }

    fn test_connection(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn accounts(&self) -> Vec<Account> {
        self.inner.accounts()
    }

    fn balance(&self, account: &str) -> Option<Balance> {
        self.inner.balance(account)
    }

    fn positions(&self, account: &str) -> Vec<Position> {
        self.inner.positions(account)
    }

    fn orders(&self, account: &str) -> Vec<Order> {
        self.inner.orders(account)
    }

    fn place(
        &mut self,
        account: &str,
        intent: &OrderIntent,
        idempotency_key: &str,
    ) -> Result<PlaceAck, BrokerError> {
        self.quote(&intent.symbol);
        self.inner.place(account, intent, idempotency_key)
    }

    fn modify(&mut self, account: &str, id: &str, patch: &OrderPatch) -> Result<(), BrokerError> {
        self.inner.modify(account, id, patch)
    }

    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError> {
        self.inner.cancel(account, id)
    }

    fn close(&mut self, account: &str, part: &PartClose) -> Result<(), BrokerError> {
        self.inner.close(account, part)
    }

    fn events(&mut self) -> Vec<BrokerEvent> {
        self.inner.events()
    }

    fn resolve_unknown(
        &mut self,
        account: &str,
        client_order_id: &str,
        resolution: UnknownResolution,
    ) -> Result<(), BrokerError> {
        self.inner
            .resolve_unknown(account, client_order_id, resolution)
    }

    fn deals(&self, account: &str, since: i64) -> Vec<Deal> {
        self.inner.deals(account, since)
    }

    fn sync(&mut self, account: &str) -> Result<(), BrokerError> {
        self.inner.sync(account)
    }

    fn on_tick(&mut self, symbol: &str, bid: f64, ask: f64) {
        self.inner.on_tick(symbol, bid, ask);
    }
}

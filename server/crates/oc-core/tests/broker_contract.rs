//! 36.1 / 72.2 — the `BrokerAdapter` contract, exercised by one shared suite.
//!
//! The paper broker runs the same suite as the cTrader adapter over its fake
//! venue (and later the gateway adapter). Nothing here knows about HTTP or
//! sqlite: the contract is about accounts, positions, orders, events, unknown
//! outcomes and capabilities.

#[path = "support/broker_contract.rs"]
mod broker_contract;

use oc_core::broker::{BrokerAdapter, BrokerError, Capabilities, PaperBroker, PartClose};

/// A broker that declares `partial_close: false` still passes the shared suite:
/// the partial close is refused and the full close works.
struct NoPartial {
    inner: PaperBroker,
}

impl BrokerAdapter for NoPartial {
    fn simulated(&self) -> bool {
        self.inner.simulated()
    }
    fn test_connection(&mut self) -> Result<(), String> {
        self.inner.test_connection()
    }
    fn capabilities(&self) -> Capabilities {
        let mut capabilities = self.inner.capabilities();
        capabilities.partial_close = false;
        capabilities
    }
    fn accounts(&self) -> Vec<oc_core::broker::Account> {
        self.inner.accounts()
    }
    fn balance(&self, account: &str) -> Option<oc_core::broker::Balance> {
        self.inner.balance(account)
    }
    fn positions(&self, account: &str) -> Vec<oc_core::broker::Position> {
        self.inner.positions(account)
    }
    fn orders(&self, account: &str) -> Vec<oc_core::broker::Order> {
        self.inner.orders(account)
    }
    fn place(
        &mut self,
        account: &str,
        intent: &oc_core::broker::OrderIntent,
        idempotency_key: &str,
    ) -> Result<oc_core::broker::PlaceAck, BrokerError> {
        self.inner.place(account, intent, idempotency_key)
    }
    fn modify(
        &mut self,
        account: &str,
        id: &str,
        patch: &oc_core::broker::OrderPatch,
    ) -> Result<(), BrokerError> {
        self.inner.modify(account, id, patch)
    }
    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError> {
        self.inner.cancel(account, id)
    }
    fn close(&mut self, account: &str, part: &PartClose) -> Result<(), BrokerError> {
        let open = self
            .inner
            .positions(account)
            .into_iter()
            .find(|position| position.id == part.position_id)
            .map(|position| position.lots);
        if let Some(open) = open {
            if part.lots < open - 1e-9 {
                return Err(BrokerError::Rejected(
                    "this broker cannot close a part of a position".to_owned(),
                ));
            }
        }
        self.inner.close(account, part)
    }
    fn events(&mut self) -> Vec<oc_core::broker::BrokerEvent> {
        self.inner.events()
    }
    fn resolve_unknown(
        &mut self,
        account: &str,
        client_order_id: &str,
        resolution: oc_core::broker::UnknownResolution,
    ) -> Result<(), BrokerError> {
        self.inner
            .resolve_unknown(account, client_order_id, resolution)
    }
    fn on_tick(&mut self, symbol: &str, bid: f64, ask: f64) {
        self.inner.on_tick(symbol, bid, ask);
    }
}

#[test]
fn hedging_paper_broker_keeps_the_contract() {
    let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
    broker_contract::exercise(
        &mut broker,
        "EURUSD",
        |broker| broker.simulate_unknown_next(),
        |broker| broker.simulate_disconnect("socket closed"),
    );
}

#[test]
fn netting_paper_broker_keeps_the_contract() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    broker_contract::exercise(
        &mut broker,
        "EURUSD",
        |broker| broker.simulate_unknown_next(),
        |broker| broker.simulate_disconnect("socket closed"),
    );
}

#[test]
fn a_broker_without_partial_close_keeps_the_contract() {
    let mut broker = NoPartial {
        inner: PaperBroker::netting("demo", "Demo", 10_000.0),
    };
    broker_contract::exercise(
        &mut broker,
        "EURUSD",
        |broker| broker.inner.simulate_unknown_next(),
        |broker| broker.inner.simulate_disconnect("socket closed"),
    );
}

#[test]
fn a_disconnect_is_an_event_and_the_book_still_answers() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    broker.on_tick("EURUSD", 1.1000, 1.1002);
    broker.simulate_disconnect("socket closed");
    assert!(broker
        .events()
        .iter()
        .any(|event| matches!(event, oc_core::broker::BrokerEvent::Disconnected { .. })));
    // Losing the stream does not lose the book.
    assert_eq!(broker.accounts().len(), 1);
    assert_eq!(
        broker.capabilities().mode,
        oc_core::broker::AccountingMode::Netting
    );
}

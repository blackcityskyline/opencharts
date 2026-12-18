//! 36.1 / 72.2 — the `BrokerAdapter` contract, exercised by one shared suite.
//!
//! The paper broker runs the same suite as the cTrader adapter over its fake
//! venue (and later the gateway adapter). Nothing here knows about HTTP or
//! sqlite: the contract is about accounts, positions, orders, events, unknown
//! outcomes and capabilities.

#[path = "support/broker_contract.rs"]
mod broker_contract;

use oc_core::broker::{
    BrokerAdapter, BrokerError, BrokerEvent, Capabilities, OrderIntent, OrderStatus, OrderType,
    PaperBroker, PartClose, Side,
};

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
    assert!(PaperBroker::hedging("demo", "Demo", 10_000.0).capabilities().partial_close);
    broker_contract::exercise(
        &mut broker,
        "EURUSD",
        true,
        |broker| broker.simulate_unknown_next(),
        |broker| broker.simulate_disconnect("socket closed"),
    );
}

#[test]
fn netting_paper_broker_keeps_the_contract() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    assert!(broker.capabilities().partial_close);
    broker_contract::exercise(
        &mut broker,
        "EURUSD",
        true,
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
        false,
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


fn intent(kind: OrderType, side: Side, lots: f64) -> OrderIntent {
    OrderIntent {
        symbol: "EURUSD".to_owned(),
        side,
        kind,
        lots,
        price: None,
        stop: Some(1.0950),
        take: Some(1.1150),
    }
}

/// The paper broker's own contract details the remote adapters do not share:
/// a market order pays the ask, a resting limit fills on the next tick.
#[test]
fn paper_broker_fills_on_the_tick_and_rests_a_limit() {
    let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
    assert!(broker.capabilities().partial_close);
    assert_eq!(
        broker.balance("demo").expect("balance").balance,
        10_000.0
    );
    broker.on_tick("EURUSD", 1.1000, 1.1002);
    broker
        .place(
            "demo",
            &intent(OrderType::Market, Side::Buy, 1.0),
            "key-1",
        )
        .expect("a market order is accepted");
    let events = broker.events();
    let fill = events
        .iter()
        .find_map(|event| match event {
            BrokerEvent::Filled { price, .. } => Some(*price),
            _ => None,
        })
        .expect("a fill event");
    assert_eq!(fill, 1.1002, "a buy pays the ask");
    assert!(matches!(events[0], BrokerEvent::Filled { .. }), "the fill is the first event");

    let replay = broker
        .place("demo", &intent(OrderType::Market, Side::Buy, 1.0), "key-1")
        .expect("a replay is an answer");
    assert_eq!(replay.status, OrderStatus::Filled);
    assert!(broker.events().is_empty(), "a replay emits nothing");
    assert_eq!(broker.orders("demo").len(), 1);
    assert_eq!(broker.positions("demo")[0].lots, 1.0);

    let limit = OrderIntent {
        price: Some(1.0990),
        ..intent(OrderType::Limit, Side::Buy, 0.5)
    };
    let working = broker
        .place("demo", &limit, "key-2")
        .expect("a limit is accepted");
    assert_eq!(working.status, OrderStatus::Working);
    assert!(broker.events().is_empty());
    broker.on_tick("EURUSD", 1.0989, 1.0990);
    let orders = broker.orders("demo");
    let limit = orders
        .iter()
        .find(|order| order.id == working.order_id)
        .expect("the limit order");
    assert_eq!(limit.status, OrderStatus::Filled);
}

/// Netting keeps one position, averages its entry and refuses an oversized
/// close with a rejection event.
#[test]
fn netting_paper_broker_averages_entry_and_refuses_an_oversized_close() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    broker.on_tick("EURUSD", 1.1000, 1.1002);
    broker
        .place("demo", &intent(OrderType::Market, Side::Buy, 1.0), "n-1")
        .expect("accepted");
    broker
        .place("demo", &intent(OrderType::Market, Side::Buy, 0.5), "n-2")
        .expect("accepted");
    let positions = broker.positions("demo");
    assert_eq!(positions.len(), 1);
    assert!((positions[0].lots - 1.5).abs() < 1e-9);
    assert!((positions[0].entry - 1.1002).abs() < 1e-9);
    broker.events();

    broker.on_tick("EURUSD", 1.1010, 1.1012);
    broker
        .place("demo", &intent(OrderType::Market, Side::Sell, 0.5), "n-3")
        .expect("a sell reduces the long");
    assert!((broker.positions("demo")[0].lots - 1.0).abs() < 1e-9);

    let position = broker.positions("demo")[0].clone();
    let too_large = broker.close(
        "demo",
        &PartClose {
            position_id: position.id,
            lots: 5.0,
        },
    );
    assert!(matches!(too_large, Err(BrokerError::TooLarge)));
    assert!(broker
        .events()
        .iter()
        .any(|event| matches!(event, BrokerEvent::Rejected { .. })));
}

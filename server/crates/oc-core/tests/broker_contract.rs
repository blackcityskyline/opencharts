//! 36.1 — the `BrokerAdapter` contract, exercised by one suite.
//!
//! Every future platform adapter runs this same list of calls; the paper broker
//! is the first implementation. Nothing here knows about HTTP or sqlite: the
//! contract is about accounts, positions, orders and the event stream.

use oc_core::broker::{
    AccountingMode, BrokerAdapter, BrokerError, BrokerEvent, OrderIntent, OrderPatch, OrderStatus,
    OrderType, PaperBroker, PartClose, Side,
};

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

fn account(broker: &mut PaperBroker) -> String {
    let accounts = broker.accounts();
    assert_eq!(
        accounts.len(),
        1,
        "the paper broker offers one demo account"
    );
    assert!(broker.balance(&accounts[0].id).is_some());
    accounts[0].id.clone()
}

fn filled_price(events: &[BrokerEvent]) -> f64 {
    events
        .iter()
        .find_map(|event| match event {
            BrokerEvent::Filled { price, .. } => Some(*price),
            _ => None,
        })
        .expect("a fill event")
}

/// The shared suite. One implementation, every adapter.
fn exercise(broker: &mut PaperBroker) {
    let capabilities = broker.capabilities();
    assert!(capabilities.partial_close);
    assert!(capabilities.modify_sl_tp);
    assert!(capabilities.account_metrics);

    let account = account(broker);
    assert_eq!(broker.balance(&account).unwrap().balance, 10_000.0);

    // A market order fills on the tick: a buy pays the ask.
    broker.on_tick("EURUSD", 1.1000, 1.1002);
    let placed = broker
        .place(
            &account,
            &intent(OrderType::Market, Side::Buy, 1.0),
            "key-1",
        )
        .expect("a market order is accepted");
    let events = broker.events();
    assert_eq!(filled_price(&events), 1.1002);
    assert!(matches!(events[0], BrokerEvent::Filled { .. }));

    let positions = broker.positions(&account);
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].lots, 1.0);
    assert_eq!(positions[0].stop, Some(1.0950));
    assert_eq!(positions[0].take, Some(1.1150));

    // The same idempotency key never duplicates the order or the fill.
    let replay = broker
        .place(
            &account,
            &intent(OrderType::Market, Side::Buy, 1.0),
            "key-1",
        )
        .expect("a replay is an answer, not an error");
    assert_eq!(replay.order_id, placed.order_id);
    assert!(broker.events().is_empty(), "a replay emits nothing");
    assert_eq!(broker.orders(&account).len(), 1);
    assert_eq!(broker.positions(&account)[0].lots, 1.0);

    // A working limit order waits for the price, then fills.
    let limit = OrderIntent {
        price: Some(1.0990),
        ..intent(OrderType::Limit, Side::Buy, 0.5)
    };
    let working = broker
        .place(&account, &limit, "key-2")
        .expect("a limit is accepted");
    assert_eq!(working.status, OrderStatus::Working);
    assert!(broker.events().is_empty());
    broker.on_tick("EURUSD", 1.0989, 1.0990);
    assert_eq!(broker.orders(&account)[1].status, OrderStatus::Filled);

    // Modify then cancel another working order.
    let ahead = OrderIntent {
        price: Some(1.0500),
        stop: Some(1.0300),
        take: Some(1.0700),
        ..intent(OrderType::Limit, Side::Buy, 0.25)
    };
    let far = broker.place(&account, &ahead, "key-3").expect("accepted");
    broker
        .modify(
            &account,
            &far.order_id,
            &OrderPatch {
                price: Some(1.0400),
                ..OrderPatch::default()
            },
        )
        .expect("modify a working order");
    assert_eq!(broker.orders(&account)[2].price, Some(1.0400));
    let cancelled = broker
        .place(
            &account,
            &OrderIntent {
                price: Some(1.0100),
                ..intent(OrderType::Limit, Side::Buy, 0.1)
            },
            "key-4",
        )
        .expect("accepted");
    broker
        .cancel(&account, &cancelled.order_id)
        .expect("cancel");
    assert!(broker
        .orders(&account)
        .iter()
        .any(|order| { order.id == cancelled.order_id && order.status == OrderStatus::Cancelled }));

    // Partial close leaves the rest open and says how much it closed.
    let position = broker.positions(&account)[0].clone();
    broker.on_tick("EURUSD", 1.1010, 1.1012);
    broker
        .close(
            &account,
            &PartClose {
                position_id: position.id.clone(),
                lots: 0.4,
            },
        )
        .expect("a partial close");
    let rest = broker
        .positions(&account)
        .into_iter()
        .find(|p| p.id == position.id)
        .expect("the remainder is still open");
    assert!((rest.lots - 0.6).abs() < 1e-9);
    assert!(broker.events().iter().any(|event| matches!(
        event,
        BrokerEvent::Closed { lots, price, .. } if (*lots - 0.4).abs() < 1e-9 && (*price - 1.1010).abs() < 1e-9
    )));

    // A rejection is an event, not a panic, and it opens nothing.
    let open = broker.positions(&account).len();
    let rejected = broker.place(&account, &intent(OrderType::Market, Side::Buy, 0.0), "bad");
    assert!(matches!(rejected, Err(BrokerError::Rejected(_))));
    assert!(broker
        .events()
        .iter()
        .any(|event| matches!(event, BrokerEvent::Rejected { .. })));
    assert_eq!(broker.positions(&account).len(), open);
}

#[test]
fn hedging_paper_broker_keeps_the_contract() {
    let mut broker = PaperBroker::hedging("demo", "Demo", 10_000.0);
    exercise(&mut broker);
}

#[test]
fn netting_paper_broker_keeps_the_contract() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    let account = account(&mut broker);
    broker.on_tick("EURUSD", 1.1000, 1.1002);

    // Netting: a second buy grows the one position; a sell reduces it.
    broker
        .place(&account, &intent(OrderType::Market, Side::Buy, 1.0), "n-1")
        .expect("accepted");
    broker
        .place(&account, &intent(OrderType::Market, Side::Buy, 0.5), "n-2")
        .expect("accepted");
    let positions = broker.positions(&account);
    assert_eq!(positions.len(), 1, "netting keeps one position per symbol");
    assert!((positions[0].lots - 1.5).abs() < 1e-9);
    assert!((positions[0].entry - 1.1002).abs() < 1e-9);

    broker.on_tick("EURUSD", 1.1010, 1.1012);
    broker
        .place(&account, &intent(OrderType::Market, Side::Sell, 0.5), "n-3")
        .expect("a sell reduces the long");
    assert!((broker.positions(&account)[0].lots - 1.0).abs() < 1e-9);

    // A close larger than the position is refused, with an event.
    let position = broker.positions(&account)[0].clone();
    let too_large = broker.close(
        &account,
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

#[test]
fn a_disconnect_is_an_event_and_the_book_still_answers() {
    let mut broker = PaperBroker::netting("demo", "Demo", 10_000.0);
    broker.on_tick("EURUSD", 1.1000, 1.1002);
    broker.simulate_disconnect("socket closed");
    assert!(broker
        .events()
        .iter()
        .any(|event| matches!(event, BrokerEvent::Disconnected { .. })));
    // Losing the stream does not lose the book.
    assert_eq!(broker.accounts().len(), 1);
    assert_eq!(broker.capabilities().mode, AccountingMode::Netting);
}

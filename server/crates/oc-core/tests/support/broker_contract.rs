//! 36.1 / 72.2 — the one `BrokerAdapter` contract suite.
//!
//! Included by `oc-core/tests/broker_contract.rs` (the paper brokers and a
//! broker without partial close) and by the cTrader adapter's integration test
//! (over the fake venue). A later gateway adapter includes the same file; the
//! suite never knows about HTTP or sqlite.

use oc_core::broker::{
    AccountingMode, BrokerAdapter, BrokerError, BrokerEvent, CloseReason, OrderIntent, OrderPatch,
    OrderStatus, OrderType, PartClose, Side, UnknownResolution,
};

pub fn market_intent(symbol: &str, side: Side, lots: f64) -> OrderIntent {
    OrderIntent {
        symbol: symbol.to_owned(),
        side,
        kind: OrderType::Market,
        lots,
        price: None,
        stop: Some(1.0950),
        take: Some(1.1150),
    }
}

fn limit_intent(
    symbol: &str,
    side: Side,
    lots: f64,
    price: f64,
    stop: Option<f64>,
    take: Option<f64>,
) -> OrderIntent {
    OrderIntent {
        symbol: symbol.to_owned(),
        side,
        kind: OrderType::Limit,
        lots,
        price: Some(price),
        stop,
        take,
    }
}

fn find_position<B: BrokerAdapter>(
    broker: &B,
    account: &str,
    symbol: &str,
) -> Vec<oc_core::broker::Position> {
    broker
        .positions(account)
        .into_iter()
        .filter(|position| position.symbol == symbol)
        .collect()
}

/// The shared suite. `arm_unknown` makes the next `place` lose its answer;
/// `disconnect` triggers one disconnect event without changing the book.
pub fn exercise<B: BrokerAdapter>(
    broker: &mut B,
    symbol: &str,
    expect_partial_close: bool,
    mut arm_unknown: impl FnMut(&mut B),
    mut disconnect: impl FnMut(&mut B),
) {
    let capabilities = broker.capabilities();
    if expect_partial_close {
        assert!(capabilities.partial_close);
    }
    assert!(capabilities.modify_sl_tp);
    assert!(capabilities.account_metrics);

    let accounts = broker.accounts();
    assert!(!accounts.is_empty(), "an adapter offers an account");
    let account = accounts[0].id.clone();
    assert!(broker.balance(&account).is_some());

    // A market order fills: with the paper broker it takes the current tick,
    // with a venue adapter the venue's fill is the answer.
    broker.on_tick(symbol, 1.1000, 1.1002);
    let placed = broker
        .place(&account, &market_intent(symbol, Side::Buy, 1.0), "key-1")
        .expect("a market order is accepted");
    assert_eq!(placed.status, OrderStatus::Filled);
    assert!(placed.filled_price.is_some_and(|price| price > 0.0));
    let events = broker.events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Filled { lots, price, .. }
                if (*lots - 1.0).abs() < 1e-9 && *price > 0.0
        )),
        "a fill is an event: {events:?}"
    );
    let positions = find_position(broker, &account, symbol);
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].lots, 1.0);
    assert_eq!(positions[0].stop, Some(1.0950));
    assert_eq!(positions[0].take, Some(1.1150));

    // The same idempotency key never duplicates the order or the fill.
    let orders_before = broker.orders(&account).len();
    let positions_before = broker.positions(&account);
    let replay = broker
        .place(&account, &market_intent(symbol, Side::Buy, 1.0), "key-1")
        .expect("a replay is an answer, not an error");
    assert_eq!(replay.order_id, placed.order_id);
    assert_eq!(replay.status, placed.status);
    assert!(broker.events().is_empty(), "a replay emits nothing");
    assert_eq!(broker.orders(&account).len(), orders_before);
    assert_eq!(broker.positions(&account), positions_before);

    // Reusing the key for another intent is refused, not a second order.
    let mismatch = broker.place(&account, &market_intent(symbol, Side::Buy, 2.0), "key-1");
    assert!(
        matches!(mismatch, Err(BrokerError::IdempotencyReuseMismatch)),
        "key reuse with another intent answered {mismatch:?}"
    );
    assert!(broker.events().is_empty());
    assert_eq!(broker.positions(&account), positions_before);

    // Hedging keeps two positions; netting keeps one per symbol and a sell
    // reduces it.
    match capabilities.mode {
        AccountingMode::Hedging => {
            broker
                .place(&account, &market_intent(symbol, Side::Buy, 0.5), "mode-2")
                .expect("a second hedged order");
            broker.events();
            let positions = find_position(broker, &account, symbol);
            assert_eq!(positions.len(), 2, "hedging keeps both positions");
        }
        AccountingMode::Netting => {
            broker
                .place(&account, &market_intent(symbol, Side::Buy, 0.5), "mode-2")
                .expect("a second netted order");
            broker.events();
            let positions = find_position(broker, &account, symbol);
            assert_eq!(positions.len(), 1, "netting keeps one position per symbol");
            assert!((positions[0].lots - 1.5).abs() < 1e-9, "{positions:?}");

            broker
                .place(&account, &market_intent(symbol, Side::Sell, 0.5), "mode-3")
                .expect("a sell reduces the net position");
            broker.events();
            let positions = find_position(broker, &account, symbol);
            assert_eq!(positions.len(), 1);
            assert!((positions[0].lots - 1.0).abs() < 1e-9, "{positions:?}");
        }
    }

    // A working limit order rests, can be modified, and can be cancelled.
    let working = broker
        .place(
            &account,
            &limit_intent(symbol, Side::Buy, 0.5, 1.0990, Some(1.0950), Some(1.1150)),
            "key-2",
        )
        .expect("a limit is accepted");
    assert_eq!(working.status, OrderStatus::Working);
    assert!(broker.events().is_empty());
    assert!(broker
        .orders(&account)
        .iter()
        .any(|order| order.id == working.order_id && order.status == OrderStatus::Working));

    let far = broker
        .place(
            &account,
            &limit_intent(symbol, Side::Buy, 0.25, 1.0500, Some(1.0300), Some(1.0700)),
            "key-3",
        )
        .expect("a far limit is accepted");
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
    assert!(
        broker
            .orders(&account)
            .iter()
            .any(|order| order.id == far.order_id && order.price == Some(1.0400)),
        "the amended price is in the book"
    );
    broker.cancel(&account, &far.order_id).expect("cancel");
    assert!(broker
        .orders(&account)
        .iter()
        .any(|order| order.id == far.order_id && order.status == OrderStatus::Cancelled));
    assert!(broker.events().iter().any(|event| matches!(
        event,
        BrokerEvent::Cancelled { order_id, .. } if *order_id == far.order_id
    )));

    // Partial close present or absent per `Capabilities`, then the full close.
    let target = find_position(broker, &account, symbol)
        .into_iter()
        .find(|position| (position.lots - 1.0).abs() < 1e-9)
        .expect("the one-lot position");
    broker.events();
    if capabilities.partial_close {
        broker
            .close(
                &account,
                &PartClose {
                    position_id: target.id.clone(),
                    lots: 0.4,
                },
            )
            .expect("a partial close");
        let rest = broker
            .positions(&account)
            .into_iter()
            .find(|position| position.id == target.id)
            .expect("the remainder is still open");
        assert!((rest.lots - 0.6).abs() < 1e-9, "{rest:?}");
        let events = broker.events();
        assert!(
            events.iter().any(|event| matches!(
                event,
                BrokerEvent::Closed { lots, reason, .. }
                    if (*lots - 0.4).abs() < 1e-9 && *reason == CloseReason::Partial
            )),
            "a partial close says how much it closed: {events:?}"
        );
        broker
            .close(
                &account,
                &PartClose {
                    position_id: target.id.clone(),
                    lots: 0.6,
                },
            )
            .expect("close the remainder");
        let events = broker.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BrokerEvent::Closed { lots, reason, .. }
                if (*lots - 0.6).abs() < 1e-9 && *reason == CloseReason::Full
        )));
    } else {
        let refused = broker.close(
            &account,
            &PartClose {
                position_id: target.id.clone(),
                lots: 0.4,
            },
        );
        assert!(
            matches!(
                refused,
                Err(BrokerError::NotSupported | BrokerError::Rejected(_))
            ),
            "a partial close on a broker without it answered {refused:?}"
        );
        let still = broker
            .positions(&account)
            .into_iter()
            .find(|position| position.id == target.id)
            .expect("a refused partial close leaves the whole position");
        assert!((still.lots - 1.0).abs() < 1e-9);
        broker
            .close(
                &account,
                &PartClose {
                    position_id: target.id.clone(),
                    lots: 1.0,
                },
            )
            .expect("a full close is still allowed");
    }
    assert!(broker
        .positions(&account)
        .iter()
        .all(|position| position.id != target.id));

    // A rejection is an event, not a panic, and it opens nothing.
    broker.events();
    let open = broker.positions(&account).len();
    let rejected = broker.place(&account, &market_intent(symbol, Side::Buy, 0.0), "bad");
    assert!(matches!(rejected, Err(BrokerError::Rejected(_))));
    let events = broker.events();
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Rejected { idempotency_key, reason, .. }
                if idempotency_key == "bad" && !reason.is_empty()
        )),
        "a rejection is an event: {events:?}"
    );
    assert_eq!(broker.positions(&account).len(), open);

    // A disconnect is an event and the book still answers.
    broker.events();
    disconnect(broker);
    let events = broker.events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Disconnected { .. })),
        "a disconnect is an event: {events:?}"
    );
    assert!(!broker.accounts().is_empty());
    assert!(broker.balance(&account).is_some());
    assert_eq!(broker.capabilities().mode, capabilities.mode);

    // An unanswered place is an unknown order: not rejected, not accepted,
    // not retried by the adapter, and the key stays taken until resolution.
    broker.events();
    let open = broker.positions(&account);
    arm_unknown(broker);
    let unknown = broker.place(
        &account,
        &market_intent(symbol, Side::Buy, 0.25),
        "unknown-1",
    );
    assert!(
        matches!(unknown, Err(BrokerError::UnknownOutcome(_))),
        "a lost answer answered {unknown:?}"
    );
    let events = broker.events();
    assert!(
        events.iter().all(|event| !matches!(
            event,
            BrokerEvent::Filled { .. } | BrokerEvent::Rejected { .. } | BrokerEvent::Closed { .. }
        )),
        "an unknown outcome is neither accepted nor rejected: {events:?}"
    );
    assert_eq!(broker.positions(&account), open);
    let order = broker
        .orders(&account)
        .into_iter()
        .find(|order| order.idempotency_key == "unknown-1")
        .expect("the unknown order is listed");
    assert_eq!(order.status, OrderStatus::Unknown);

    // The same key is not sent again; another intent on it is a mismatch.
    let retry = broker.place(
        &account,
        &market_intent(symbol, Side::Buy, 0.25),
        "unknown-1",
    );
    assert!(matches!(retry, Err(BrokerError::UnknownOutcome(_))));
    let mismatch = broker.place(
        &account,
        &market_intent(symbol, Side::Buy, 0.5),
        "unknown-1",
    );
    assert!(matches!(
        mismatch,
        Err(BrokerError::IdempotencyReuseMismatch)
    ));
    assert_eq!(broker.positions(&account), open);

    // Closing it as not delivered frees the key; the retry is a new order.
    broker
        .resolve_unknown(&account, "unknown-1", UnknownResolution::NotDelivered)
        .expect("resolve the unknown order");
    assert!(broker.orders(&account).iter().all(
        |order| !(order.idempotency_key == "unknown-1" && order.status == OrderStatus::Unknown)
    ));
    let placed_again = broker
        .place(
            &account,
            &market_intent(symbol, Side::Buy, 0.25),
            "unknown-1",
        )
        .expect("the released key places a new order");
    assert_eq!(placed_again.status, OrderStatus::Filled);
    assert!(broker.events().iter().any(|event| matches!(
        event,
        BrokerEvent::Filled { lots, .. } if (*lots - 0.25).abs() < 1e-9
    )));

    // A second unanswered place that the venue did hold is adopted by its key:
    // the unknown row becomes a known order, the position appears, and the key
    // replays the adopted answer instead of sending another order.
    let lots_before: f64 = broker.positions(&account).iter().map(|row| row.lots).sum();
    broker.events();
    arm_unknown(broker);
    let unknown = broker.place(
        &account,
        &market_intent(symbol, Side::Buy, 0.25),
        "unknown-2",
    );
    assert!(
        matches!(unknown, Err(BrokerError::UnknownOutcome(_))),
        "{unknown:?}"
    );
    broker
        .orders(&account)
        .into_iter()
        .find(|order| order.idempotency_key == "unknown-2" && order.status == OrderStatus::Unknown)
        .expect("the second unknown order is listed");
    broker
        .resolve_unknown(&account, "unknown-2", UnknownResolution::Adopted)
        .expect("adopt the unknown order");
    assert!(
        broker
            .orders(&account)
            .iter()
            .all(|order| !(order.idempotency_key == "unknown-2"
                && order.status == OrderStatus::Unknown)),
        "the adopted order is no longer unknown"
    );
    let lots_after: f64 = broker.positions(&account).iter().map(|row| row.lots).sum();
    assert!(
        (lots_after - lots_before - 0.25).abs() < 1e-9,
        "adopting opened the missing position: before {lots_before}, after {lots_after}"
    );
    let events = broker.events();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Filled { .. })),
        "adopting a filled order emits its fill: {events:?}"
    );
    let replay = broker
        .place(
            &account,
            &market_intent(symbol, Side::Buy, 0.25),
            "unknown-2",
        )
        .expect("the adopted key replays its answer");
    assert_eq!(replay.status, OrderStatus::Filled);
    let lots_replayed: f64 = broker.positions(&account).iter().map(|row| row.lots).sum();
    assert!(
        (lots_replayed - lots_after).abs() < 1e-9,
        "a replay placed another order"
    );
}

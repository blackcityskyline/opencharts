//! 72.3 — gateway protocol v1 and `GatewayBroker` over a WebSocket.
//!
//! The shared 36.1/72.2 contract suite runs against a `FakeGateway` in both
//! accounting modes. The protocol tests pin the version error, refusal of
//! non-finite/off-grid numbers, omitted cost fields becoming `costs_unknown`,
//! credential hygiene over a full session, and the `mt5` platform label
//! selecting the gateway adapter.

#[path = "../../oc-core/tests/support/broker_contract.rs"]
mod broker_contract;
#[path = "support/fake_gateway.rs"]
mod fake_gateway;

use std::{
    io::Write,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    response::Response,
};
use fake_gateway::FakeGateway;
use oc_core::broker::{
    AccountingMode, BrokerAdapter, BrokerError, BrokerEvent, Delivery, OrderIntent, OrderPatch,
    OrderStatus, OrderType, PartClose, Side,
};
use ocd::{
    app, db,
    gateway_broker::{GatewayBroker, GatewayCredentials},
    secrets::SecretStore,
    AppState,
};
use serde_json::{json, Value};
use tower::ServiceExt;

fn credentials(fake: &FakeGateway, url: &str) -> GatewayCredentials {
    GatewayCredentials {
        url: url.to_owned(),
        token: fake.token(),
        account: fake.account_id(),
    }
}

async fn open(fake: &FakeGateway, url: &str) -> GatewayBroker {
    GatewayBroker::open(
        &credentials(fake, url),
        &ocd::net::Route::direct(),
        Duration::from_millis(250),
        "demo",
        None,
    )
    .await
    .expect("the gateway session opens")
}

async fn on_wire<T: Send + 'static>(
    broker: &Arc<Mutex<GatewayBroker>>,
    call: impl FnOnce(&mut GatewayBroker) -> T + Send + 'static,
) -> T {
    let broker = broker.clone();
    tokio::task::spawn_blocking(move || call(&mut broker.lock().expect("broker")))
        .await
        .expect("the blocking call finished")
}

async fn contract(mode: AccountingMode, partial_close: bool) {
    let mut fake = FakeGateway::new(mode);
    if !partial_close {
        fake = FakeGateway::without_partial_close(mode);
    }
    let (fake, url) = FakeGateway::serve(fake).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let mut phase = 0_u8;
    let arm_fake = fake.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut guard = broker.lock().expect("broker");
        broker_contract::exercise(
            &mut *guard,
            "EURUSD",
            partial_close,
            |_broker| {
                if phase == 0 {
                    arm_fake.timeout_next_place(false);
                } else {
                    arm_fake.timeout_next_place(true);
                }
                phase += 1;
            },
            |broker| broker.simulate_disconnect("socket closed"),
        );
    });
    if let Err(error) = result.await {
        panic!("the gateway contract panicked: {error}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hedging_gateway_broker_passes_the_shared_contract_suite() {
    contract(AccountingMode::Hedging, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn netting_gateway_broker_passes_the_shared_contract_suite() {
    contract(AccountingMode::Netting, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_without_partial_close_passes_the_shared_contract_suite() {
    contract(AccountingMode::Netting, false).await;
}

#[tokio::test]
async fn protocol_version_mismatch_is_one_named_error() {
    let (fake, url) =
        FakeGateway::serve(FakeGateway::with_version(AccountingMode::Hedging, 2)).await;
    let error = GatewayBroker::open(
        &credentials(&fake, &url),
        &ocd::net::Route::direct(),
        Duration::from_millis(250),
        "demo",
        None,
    )
    .await
    .err()
    .expect("a wrong protocol version is refused");
    match error {
        BrokerError::ProtocolVersionMismatch { expected, got } => {
            assert_eq!(expected, 1);
            assert_eq!(got, 2);
        }
        other => panic!("expected one named protocol version error, got {other:?}"),
    }
}

#[test]
fn the_gateway_protocol_schema_is_versioned_v1_and_covers_section_two() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/gateway-v1.schema.json");
    let text = std::fs::read_to_string(&path).expect("docs/gateway-v1.schema.json must exist");
    let schema: Value = serde_json::from_str(&text).expect("valid JSON schema");
    assert_eq!(schema["x-protocol-version"], json!(1));
    assert!(
        schema["$id"]
            .as_str()
            .is_some_and(|id| id.contains("gateway-v1")),
        "{schema}"
    );
    for method in [
        "hello", "snapshot", "symbols", "place", "modify", "cancel", "close", "deals", "candles",
        "ticks",
    ] {
        assert!(
            text.contains(&format!("\"{method}\"")),
            "schema is missing method {method}"
        );
    }
    for event in [
        "fill",
        "close",
        "reject",
        "order_changed",
        "position_changed",
        "disconnected",
        "reconnected",
        "heartbeat",
    ] {
        assert!(
            text.contains(&format!("\"{event}\"")),
            "schema is missing event {event}"
        );
    }
    let hello_account = schema
        .pointer("/$defs/hello/response/properties/accounts/items")
        .expect("hello account schema");
    let required = hello_account
        .get("required")
        .and_then(Value::as_array)
        .expect("hello account required fields");
    assert!(
        required.iter().any(|field| field == "environment"),
        "hello account environment must be required: {required:?}"
    );
    assert_eq!(
        hello_account.pointer("/properties/environment/enum"),
        Some(&json!(["demo", "live", "contest"])),
        "hello account environment values"
    );
    let design = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/design/BROKER_GATEWAY.md"),
    )
    .expect("design doc");
    assert!(
        design.contains("`environment`") && design.contains("contest"),
        "the design doc must describe the hello account environment"
    );
}

fn hello_result(environment: Option<&str>) -> Value {
    let mut account = json!({
        "id": "gw-1",
        "label": "Gateway Demo",
        "currency": "USD",
        "mode": "hedging",
        "capabilities": {
            "partial_close": true,
            "modify_sl_tp": true,
            "delivery": "stream",
            "history_depth_days": 3650,
            "rate_limits": { "per_second": 50, "per_minute": 0 },
            "account_metrics": true
        }
    });
    if let Some(environment) = environment {
        account["environment"] = json!(environment);
    }
    json!({ "version": 1, "accounts": [account] })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_account_must_declare_an_environment() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.override_next_result("hello", hello_result(None));
    let result = GatewayBroker::open(
        &credentials(&fake, &url),
        &ocd::net::Route::direct(),
        Duration::from_millis(250),
        "demo",
        None,
    )
    .await;
    assert!(
        result.is_err(),
        "a gateway hello that omits environment must be refused"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_environment_that_disagrees_with_the_account_label_is_named() {
    for (label, gateway) in [("demo", "live"), ("live", "demo")] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        fake.override_next_result("hello", hello_result(Some(gateway)));
        let error = GatewayBroker::open(
            &credentials(&fake, &url),
            &ocd::net::Route::direct(),
            Duration::from_millis(250),
            label,
            None,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{label} label with {gateway} gateway must not open"));
        let shown = format!("{error}");
        assert!(
            shown.contains("environment_mismatch"),
            "{label} label with {gateway} gateway: {shown}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_partial_fill_reports_the_answer_lots() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.override_next_result(
        "place",
        json!({
            "outcome": "accepted",
            "order_id": "7001",
            "status": "filled",
            "filled_price": 1.1002,
            "filled_lots": 0.4,
            "position_id": "9001",
            "position": {
                "id": "9001",
                "symbol": "EURUSD",
                "side": "buy",
                "lots": 0.4,
                "entry": 1.1002,
                "stop": 1.0950,
                "take": 1.1150,
                "opened_at": 100
            },
            "ts": 100
        }),
    );
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    let ack = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 1.0),
            "partial-fill-1",
        )
    })
    .await
    .expect("a partial fill is accepted");
    let ack_json = serde_json::to_value(&ack).expect("ack serialises");
    assert_eq!(
        ack_json.get("filled_lots").and_then(Value::as_f64),
        Some(0.4),
        "the ack must report the filled lots: {ack_json}"
    );
    let events = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Filled { lots, .. } if (*lots - 0.4).abs() < 1e-9
        )),
        "the fill event must report 0.4 lots: {events:?}"
    );
    let positions = on_wire(&broker, move |broker| broker.positions(&account)).await;
    assert_eq!(positions.len(), 1, "{positions:?}");
    assert!(
        (positions[0].lots - 0.4).abs() < 1e-9,
        "the position must report the filled lots: {positions:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_filled_answer_without_or_with_bad_lots_is_refused() {
    let cases = [
        json!({
            "outcome": "accepted",
            "order_id": "7001",
            "status": "filled",
            "filled_price": 1.1002,
            "position_id": "9001",
            "ts": 100
        }),
        json!({
            "outcome": "accepted",
            "order_id": "7001",
            "status": "filled",
            "filled_price": 1.1002,
            "filled_lots": 0.333,
            "position_id": "9001",
            "ts": 100
        }),
        json!({
            "outcome": "accepted",
            "order_id": "7001",
            "status": "filled",
            "filled_price": 1.1002,
            "filled_lots": 1.5,
            "position_id": "9001",
            "ts": 100
        }),
    ];
    for (index, result) in cases.into_iter().enumerate() {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        fake.override_next_result("place", result);
        let broker = Arc::new(Mutex::new(open(&fake, &url).await));
        let account = fake.account_id();
        let placed_account = account.clone();
        let placed = on_wire(&broker, move |broker| {
            broker.place(
                &placed_account,
                &broker_contract::market_intent("EURUSD", Side::Buy, 1.0),
                &format!("bad-filled-lots-{index}"),
            )
        })
        .await;
        assert!(
            matches!(placed, Err(BrokerError::UnknownOutcome(_))),
            "case {index}: {placed:?}"
        );
        let events = on_wire(&broker, |broker| broker.events()).await;
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, BrokerEvent::Filled { .. })),
            "case {index}: a refused fill answer emitted a fill: {events:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_off_grid_gateway_answer_is_refused() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.off_grid_fill_price(1.10003);
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    let result = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "off-grid-1",
        )
    })
    .await;
    assert!(result.is_err(), "an off-grid fill price must be refused");
    let positions = on_wire(&broker, move |broker| broker.positions(&account)).await;
    assert!(positions.is_empty(), "{positions:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_finite_gateway_answer_is_refused() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.non_finite_next_place();
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    let result = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "non-finite-1",
        )
    })
    .await;
    assert!(result.is_err(), "a non-finite answer must be refused");
    let positions = on_wire(&broker, move |broker| broker.positions(&account)).await;
    assert!(positions.is_empty(), "{positions:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pushed_fill_event_is_reported_with_unknown_missing_costs() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    fake.emit(json!({
        "event": "fill",
        "order_id": "9001",
        "position_id": "7001",
        "symbol": "EURUSD",
        "side": "buy",
        "price": 1.1002,
        "lots": 0.5,
        "swap": 0.0,
        "ts": 123
    }));
    let mut seen = Vec::new();
    for _ in 0..50 {
        seen.extend(on_wire(&broker, |broker| broker.events()).await);
        if seen
            .iter()
            .any(|event| matches!(event, BrokerEvent::Filled { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let fill = seen
        .iter()
        .find_map(|event| match event {
            BrokerEvent::Filled {
                order_id,
                lots,
                price,
                commission,
                swap,
                costs_unknown,
                ..
            } => Some((
                order_id.as_str(),
                *lots,
                *price,
                *commission,
                *swap,
                *costs_unknown,
            )),
            _ => None,
        })
        .expect("a pushed fill event");
    assert_eq!(fill, ("9001", 0.5, 1.1002, 0.0, 0.0, true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costs_unknown_is_set_when_the_gateway_omits_commission_or_swap() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.omit_fill_costs(None, Some(0.0));
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    let ack = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.5),
            "costs-1",
        )
    })
    .await
    .expect("fill accepted");
    assert_eq!(ack.status, OrderStatus::Filled);
    let events = on_wire(&broker, |broker| broker.events()).await;
    let fill = events
        .iter()
        .find_map(|event| match event {
            BrokerEvent::Filled {
                commission,
                swap,
                costs_unknown,
                ..
            } => Some((*commission, *swap, *costs_unknown)),
            _ => None,
        })
        .expect("a fill event");
    assert_eq!(
        fill,
        (0.0, 0.0, true),
        "missing commission is unknown, not zero"
    );
    let deals_account = account.clone();
    let deals = on_wire(&broker, move |broker| broker.deals(&deals_account, 0)).await;
    assert!(deals[0].costs_unknown, "a deal omitting costs is unknown");

    fake.omit_close_costs(Some(0.0), None);
    let positions_account = account.clone();
    let position = on_wire(&broker, move |broker| broker.positions(&positions_account))
        .await
        .into_iter()
        .next()
        .expect("position");
    let close_account = account.clone();
    let position_id = position.id;
    on_wire(&broker, move |broker| {
        broker.close(
            &close_account,
            &oc_core::broker::PartClose {
                position_id,
                lots: 0.5,
            },
        )
    })
    .await
    .expect("close accepted");
    let events = on_wire(&broker, |broker| broker.events()).await;
    let close = events
        .iter()
        .find_map(|event| match event {
            BrokerEvent::Closed {
                commission,
                swap,
                costs_unknown,
                ..
            } => Some((*commission, *swap, *costs_unknown)),
            _ => None,
        })
        .expect("a close event");
    assert_eq!(close, (0.0, 0.0, true), "missing swap is unknown, not zero");
}

#[tokio::test]
async fn hello_publishes_accounts_modes_and_capabilities() {
    let (fake, url) = FakeGateway::serve(FakeGateway::with_two_modes()).await;
    let broker = open(&fake, &url).await;
    let accounts = broker.accounts();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].id, "gw-1");
    assert_eq!(accounts[0].mode, AccountingMode::Hedging);
    assert_eq!(accounts[1].id, "gw-2");
    assert_eq!(accounts[1].mode, AccountingMode::Netting);
    let caps = broker.capabilities();
    assert_eq!(caps.mode, AccountingMode::Hedging);
    assert!(caps.partial_close);
    assert!(caps.modify_sl_tp);
    assert!(caps.account_metrics);
    assert_eq!(caps.delivery, Delivery::Stream);
    assert_eq!(caps.history_depth_days, 3650);

    let (fake_empty, url_empty) = FakeGateway::serve(FakeGateway::with_empty_capabilities(
        AccountingMode::Netting,
    ))
    .await;
    let empty = open(&fake_empty, &url_empty).await;
    let caps = empty.capabilities();
    assert_eq!(caps.mode, AccountingMode::Netting);
    assert!(!caps.partial_close);
    assert!(!caps.modify_sl_tp);
    assert!(!caps.account_metrics);
    assert_eq!(caps.delivery, Delivery::Poll);
    assert_eq!(caps.history_depth_days, 0);
    assert_eq!(caps.rate_limits.per_second, 0);
    assert_eq!(caps.rate_limits.per_minute, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_connection_is_an_event_and_new_orders_are_refused() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    fake.drop_connections();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let events = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Disconnected { .. })),
        "{events:?}"
    );
    let before = fake
        .traffic()
        .iter()
        .filter(|line| line.contains("\"method\":\"place\""))
        .count();
    let account = fake.account_id();
    let refused_account = account.clone();
    let refused = on_wire(&broker, move |broker| {
        broker.place(
            &refused_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "after-drop-1",
        )
    })
    .await;
    assert!(
        matches!(refused, Err(BrokerError::Rejected(_))),
        "a disconnected gateway refuses new orders: {refused:?}"
    );
    let after = fake
        .traffic()
        .iter()
        .filter(|line| line.contains("\"method\":\"place\""))
        .count();
    assert_eq!(before, after, "the refused order was not queued or sent");
    // Cached reads still answer while disconnected.
    let book = on_wire(&broker, move |broker| {
        (
            broker.accounts(),
            broker.balance(&account),
            broker.capabilities(),
        )
    })
    .await;
    assert!(!book.0.is_empty());
    assert!(book.1.is_some());
    assert_eq!(book.2.mode, AccountingMode::Hedging);
}

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("logs").clone()).into_owned()
    }
}

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Logs {
    type Writer = Logs;
    fn make_writer(&'a self) -> Logs {
        self.clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_terminal_credential_leaks_into_traffic_logs_or_errors() {
    let logs = Logs::default();
    let _ = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::DEBUG)
        .try_init();

    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let mut errors = Vec::new();
    let place_account = account.clone();
    let ack = on_wire(&broker, move |broker| {
        broker.place(
            &place_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "leak-1",
        )
    })
    .await;
    if let Err(error) = ack {
        errors.push(error.to_string());
    }
    let positions_account = account.clone();
    let position = on_wire(&broker, move |broker| broker.positions(&positions_account))
        .await
        .into_iter()
        .next()
        .expect("position");
    let modify_account = account.clone();
    let modify_id = position.id.clone();
    let modified = on_wire(&broker, move |broker| {
        broker.modify(
            &modify_account,
            &modify_id,
            &oc_core::broker::OrderPatch {
                stop: Some(1.0900),
                ..Default::default()
            },
        )
    })
    .await;
    if let Err(error) = modified {
        errors.push(error.to_string());
    }
    let close_account = account.clone();
    let close_position = position.id;
    let closed = on_wire(&broker, move |broker| {
        broker.close(
            &close_account,
            &oc_core::broker::PartClose {
                position_id: close_position,
                lots: 0.25,
            },
        )
    })
    .await;
    if let Err(error) = closed {
        errors.push(error.to_string());
    }
    let sync_account = account.clone();
    let _ = on_wire(&broker, move |broker| broker.sync(&sync_account)).await;
    let deals_account = account.clone();
    let _ = on_wire(&broker, move |broker| broker.deals(&deals_account, 0)).await;
    let _ = on_wire(&broker, |broker| broker.events()).await;

    // A refused token is an error, and must not echo the token it was given.
    let wrong = GatewayCredentials {
        url: url.clone(),
        token: "wrong-gateway-token-SECRET".to_owned(),
        account: account.clone(),
    };
    if let Err(error) = GatewayBroker::open(
        &wrong,
        &ocd::net::Route::direct(),
        Duration::from_millis(250),
        "demo",
        None,
    )
    .await
    {
        errors.push(format!("{error}"));
        errors.push(format!("{error:?}"));
    }

    let traffic = fake.traffic();
    let joined = traffic.join("\n");
    for secret in [fake.terminal_login(), fake.terminal_password()] {
        assert!(
            !joined.contains(&secret),
            "terminal credential reached the wire"
        );
        assert!(
            !logs.text().contains(&secret),
            "terminal credential reached logs"
        );
        assert!(
            errors.iter().all(|line| !line.contains(&secret)),
            "terminal credential reached an error: {errors:?}"
        );
    }
    let token = fake.token();
    assert!(!logs.text().contains(&token), "gateway token reached logs");
    assert!(
        errors.iter().all(|line| !line.contains(&token)),
        "gateway token reached an error: {errors:?}"
    );
    assert!(
        errors
            .iter()
            .all(|line| !line.contains("wrong-gateway-token-SECRET")),
        "a refused token was echoed in an error: {errors:?}"
    );
    for line in &traffic {
        if line.contains(&token) {
            let value: Value = serde_json::from_str(line).expect("traffic JSON");
            assert_eq!(
                value.get("method").and_then(Value::as_str),
                Some("hello"),
                "the token only travels in hello: {line}"
            );
        }
    }
}

fn request(method: Method, uri: &str, body: Option<Value>, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let body = body.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let mut request = builder.body(body).expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40001))));
    request
}

fn request_as_peer(
    peer: &str,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> Request<Body> {
    let mut request = request(method, uri, body, cookie);
    request.extensions_mut().insert(ConnectInfo(
        format!("{peer}:40000")
            .parse::<SocketAddr>()
            .expect("peer address"),
    ));
    request
}

async fn call(state: &AppState, request: Request<Body>) -> Response {
    app(state.clone()).oneshot(request).await.expect("router")
}

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn login(state: &AppState) -> String {
    let response = call(
        state,
        request(
            Method::POST,
            "/api/login",
            Some(json!({ "password": "secret" })),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("set-cookie")
        .to_str()
        .expect("ascii")
        .split(';')
        .next()
        .expect("cookie")
        .to_owned();
    cookie
        .strip_prefix("ocd_session=")
        .expect("session")
        .to_owned()
}

async fn unlock_trading(state: &AppState, session: &str) -> String {
    let cookie = format!("ocd_session={session}");
    let set = call(
        state,
        request(
            Method::POST,
            "/api/trading/pin",
            Some(json!({ "pin": "123456" })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(set.status(), StatusCode::OK, "{}", text(set).await);
    let opened = call(
        state,
        request(
            Method::POST,
            "/api/trading/unlock",
            Some(json!({ "pin": "123456" })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(opened.status(), StatusCode::OK, "{}", text(opened).await);
    let header = opened
        .headers()
        .get(header::SET_COOKIE)
        .expect("unlock cookie")
        .to_str()
        .expect("ascii");
    header
        .split(';')
        .find_map(|pair| pair.trim().strip_prefix("ocd_trading="))
        .expect("trading cookie")
        .to_owned()
}

fn gateway_symbol(symbol: &str) -> Value {
    json!({
        "symbol": symbol,
        "tick_size": 0.0001,
        "tick_value": 1.0,
        "contract_size": 100000.0,
        "lot_step": 0.01,
        "min_lot": 0.01,
        "max_lot": 100.0,
        "min_stop": 0.0
    })
}

fn limit_intent(price: f64) -> OrderIntent {
    OrderIntent {
        symbol: "EURUSD".to_owned(),
        side: Side::Buy,
        kind: OrderType::Limit,
        lots: 0.25,
        price: Some(price),
        stop: None,
        take: None,
    }
}

async fn open_position(
    fake: &FakeGateway,
    url: &str,
    key: &str,
) -> (Arc<Mutex<GatewayBroker>>, String, String) {
    let broker = Arc::new(Mutex::new(open(fake, url).await));
    let account = fake.account_id();
    let place_account = account.clone();
    let placed_key = key.to_owned();
    on_wire(&broker, move |broker| {
        broker.place(
            &place_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 1.0),
            &placed_key,
        )
    })
    .await
    .expect("position opened");
    let account_for_positions = account.clone();
    let position = on_wire(&broker, move |broker| {
        broker.positions(&account_for_positions)
    })
    .await
    .into_iter()
    .next()
    .expect("one position");
    let account_for_orders = account.clone();
    let order = on_wire(&broker, move |broker| broker.orders(&account_for_orders))
        .await
        .into_iter()
        .next()
        .expect("one order");
    (broker, account, position.id + "|" + &order.id)
}

/// 72.3 reviewer blocker 1: an ambiguous or invalid answer after `place` left
/// the backend must keep the key unknown, never free it for a second send.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ambiguous_place_answer_keeps_the_key_unknown_and_is_not_resent() {
    for (name, result) in [
        ("unparseable result", json!({ "outcome": 17 })),
        ("unrecognised outcome", json!({ "outcome": "weird" })),
        (
            "off-grid accepted fill",
            json!({
                "outcome": "accepted",
                "order_id": "bad-1",
                "status": "filled",
                "filled_price": 1.10003,
                "position_id": "bad-pos-1"
            }),
        ),
        (
            "filled without a price",
            json!({
                "outcome": "accepted",
                "order_id": "bad-2",
                "status": "filled",
                "position_id": "bad-pos-2"
            }),
        ),
    ] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        let broker = Arc::new(Mutex::new(open(&fake, &url).await));
        let account = fake.account_id();
        let placed_account = account.clone();
        fake.override_next_result("place", result);
        let intent = broker_contract::market_intent("EURUSD", Side::Buy, 0.25);
        let first_intent = intent.clone();
        let first = on_wire(&broker, move |broker| {
            broker.place(&placed_account, &first_intent, "ambiguous-1")
        })
        .await;
        assert!(
            matches!(first, Err(BrokerError::UnknownOutcome(_))),
            "{name}: the answer was {first:?}"
        );
        let orders_account = account.clone();
        let orders = on_wire(&broker, move |broker| broker.orders(&orders_account)).await;
        assert!(
            orders
                .iter()
                .any(|order| order.idempotency_key == "ambiguous-1"
                    && order.status == OrderStatus::Unknown),
            "{name}: the unknown order disappeared: {orders:?}"
        );
        let again_account = account.clone();
        let again = on_wire(&broker, move |broker| {
            broker.place(&again_account, &intent, "ambiguous-1")
        })
        .await;
        assert!(
            matches!(again, Err(BrokerError::UnknownOutcome(_))),
            "{name}: retry answered {again:?}"
        );
        let sends = fake
            .traffic()
            .iter()
            .filter(|line| line.contains("\"method\":\"place\""))
            .count();
        assert_eq!(sends, 1, "{name}: the key was sent again");
    }
}

/// 72.3 reviewer blocker 1: a JSON frame that names the request but is not a
/// valid answer envelope is still an ambiguous answer for a write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_malformed_place_envelope_keeps_the_key_unknown() {
    for (name, raw) in [
        ("missing ok", r#"{"id":{id},"broken":true}"#),
        ("non-boolean ok", r#"{"id":{id},"ok":"yes","result":{}}"#),
        ("missing error", r#"{"id":{id},"ok":false}"#),
    ] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        let broker = Arc::new(Mutex::new(open(&fake, &url).await));
        let account = fake.account_id();
        let placed_account = account.clone();
        fake.override_next_raw("place", raw);
        let intent = broker_contract::market_intent("EURUSD", Side::Buy, 0.25);
        let first_intent = intent.clone();
        let first = on_wire(&broker, move |broker| {
            broker.place(&placed_account, &first_intent, "bad-envelope-1")
        })
        .await;
        assert!(
            matches!(first, Err(BrokerError::UnknownOutcome(_))),
            "{name}: the answer was {first:?}"
        );
        let again_account = account.clone();
        let again = on_wire(&broker, move |broker| {
            broker.place(&again_account, &intent, "bad-envelope-1")
        })
        .await;
        assert!(
            matches!(again, Err(BrokerError::UnknownOutcome(_))),
            "{name}: retry answered {again:?}"
        );
        assert_eq!(
            fake.traffic()
                .iter()
                .filter(|line| line.contains("\"method\":\"place\""))
                .count(),
            1,
            "{name}: the malformed envelope freed the key"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_json_place_answer_keeps_the_key_unknown() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    fake.non_finite_next_place();
    let intent = broker_contract::market_intent("EURUSD", Side::Buy, 0.25);
    let first_intent = intent.clone();
    let first = on_wire(&broker, move |broker| {
        broker.place(&placed_account, &first_intent, "raw-ambiguous-1")
    })
    .await;
    assert!(
        matches!(first, Err(BrokerError::UnknownOutcome(_))),
        "{first:?}"
    );
    let again_account = account.clone();
    let again = on_wire(&broker, move |broker| {
        broker.place(&again_account, &intent, "raw-ambiguous-1")
    })
    .await;
    assert!(
        matches!(again, Err(BrokerError::UnknownOutcome(_))),
        "{again:?}"
    );
    let sends = fake
        .traffic()
        .iter()
        .filter(|line| line.contains("\"method\":\"place\""))
        .count();
    assert_eq!(sends, 1, "the malformed answer freed the key");
}

/// 72.3 reviewer blocker 2: close outcomes that are unknown, malformed or
/// inconsistent with the requested lots must not look like a rejection or a
/// filled close, and must keep the position operation blocked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_or_inconsistent_close_answers_keep_the_position_and_block_a_retry() {
    for (name, result) in [
        ("unknown outcome", json!({ "outcome": "unknown" })),
        ("unparseable result", json!({ "outcome": 17 })),
        ("unrecognised outcome", json!({ "outcome": "weird" })),
        (
            "a full close that returns more lots than requested",
            json!({
                "outcome": "accepted",
                "position_id": "PLACEHOLDER",
                "price": 1.1000,
                "lots": 1.0,
                "reason": "full",
                "ts": 10
            }),
        ),
    ] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        let (broker, account, ids) = open_position(&fake, &url, "close-ambiguous-open").await;
        let (position_id, _) = ids.split_once('|').expect("ids");
        let position_id = position_id.to_owned();
        let result = if result["position_id"] == json!("PLACEHOLDER") {
            let mut value = result.clone();
            value["position_id"] = json!(position_id);
            value
        } else {
            result
        };
        fake.override_next_result("close", result);
        let close_account = account.clone();
        let close_position = position_id.clone();
        let closed = on_wire(&broker, move |broker| {
            broker.close(
                &close_account,
                &PartClose {
                    position_id: close_position,
                    lots: 0.4,
                },
            )
        })
        .await;
        assert!(
            matches!(closed, Err(BrokerError::UnknownOutcome(_))),
            "{name}: close answered {closed:?}"
        );
        let positions_account = account.clone();
        let positions = on_wire(&broker, move |broker| broker.positions(&positions_account)).await;
        assert_eq!(positions.len(), 1, "{name}: {positions:?}");
        assert!(
            (positions[0].lots - 1.0).abs() < 1e-9,
            "{name}: lots changed: {positions:?}"
        );
        let retry_account = account.clone();
        let retry_position = position_id.clone();
        let retry = on_wire(&broker, move |broker| {
            broker.close(
                &retry_account,
                &PartClose {
                    position_id: retry_position,
                    lots: 0.4,
                },
            )
        })
        .await;
        assert!(
            matches!(retry, Err(BrokerError::UnknownOutcome(_))),
            "{name}: retry answered {retry:?}"
        );
        let sends = fake
            .traffic()
            .iter()
            .filter(|line| line.contains("\"method\":\"close\""))
            .count();
        assert_eq!(sends, 1, "{name}: the blocked close was sent again");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_label_with_partial_lots_keeps_the_remainder_open() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let (broker, account, ids) = open_position(&fake, &url, "close-label-open").await;
    let (position_id, _) = ids.split_once('|').expect("ids");
    let position_id = position_id.to_owned();
    fake.override_next_result(
        "close",
        json!({
            "outcome": "accepted",
            "position_id": position_id,
            "price": 1.1000,
            "lots": 0.4,
            "reason": "full",
            "ts": 10
        }),
    );
    let close_account = account.clone();
    let close_position = position_id.clone();
    on_wire(&broker, move |broker| {
        broker.close(
            &close_account,
            &PartClose {
                position_id: close_position,
                lots: 0.4,
            },
        )
    })
    .await
    .expect("a partial close with a contradictory label");
    let positions_account = account.clone();
    let positions = on_wire(&broker, move |broker| broker.positions(&positions_account)).await;
    assert_eq!(positions.len(), 1, "{positions:?}");
    assert!((positions[0].lots - 0.6).abs() < 1e-9, "{positions:?}");
    let events = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Closed {
                lots,
                reason: oc_core::broker::CloseReason::Partial,
                ..
            } if (*lots - 0.4).abs() < 1e-9
        )),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_event_with_a_contradictory_or_missing_reason_is_ignored() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let (broker, _, ids) = open_position(&fake, &url, "close-event-open").await;
    let (position_id, _) = ids.split_once('|').expect("ids");
    fake.emit(json!({
        "event": "close",
        "position_id": position_id,
        "price": 1.1000,
        "lots": 0.4,
        "reason": "garbage",
        "ts": 10
    }));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let events = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, BrokerEvent::Closed { .. })),
        "{events:?}"
    );
}

/// 72.3 reviewer blocker 3: only demo MT5 accounts may trade until 57.7;
/// `prop` is refused at creation instead of bypassing the live guard.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mt5_prop_account_is_refused() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([9_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 gateway prop",
                "platform": "mt5",
                "mode": "prop",
                "tradingEnabled": true,
                "credential": {
                    "url": url,
                    "token": fake.token(),
                    "account": fake.account_id()
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(
        created.status(),
        StatusCode::BAD_REQUEST,
        "{}",
        text(created).await
    );
}

/// 72.3 reviewer blocker 3 (caller side): an already stored non-demo MT5
/// account must open read-only, not bypass the guard because only `live`
/// was checked at the route.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mt5_non_demo_route_opens_read_only_and_refuses_orders() {
    let (fake, url) = FakeGateway::serve(FakeGateway::with_environment(
        AccountingMode::Hedging,
        "contest",
    ))
    .await;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([11_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 gateway prop seeded",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": url,
                    "token": fake.token(),
                    "account": fake.account_id()
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK, "{}", text(created).await);
    let created: Value = serde_json::from_str(&text(created).await).expect("created");
    let account = created["id"].as_str().expect("account id").to_owned();
    sqlx::query("UPDATE accounts SET mode = 'prop' WHERE id = ?")
        .bind(&account)
        .execute(&state.pool)
        .await
        .expect("update mode");
    let unlock = unlock_trading(&state, &session).await;
    let mut place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "mt5-prop-existing-1",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.5,
            "stop": 1.0950,
            "take": 1.1150
        })),
        Some(&format!("ocd_session={session}; ocd_trading={unlock}")),
    );
    place
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let placed = call(&state, place).await;
    let status = placed.status();
    let body = text(placed).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a stored non-demo MT5 account traded: {body}"
    );
    assert!(
        !fake.saw_method("place"),
        "the non-demo MT5 account sent an order to the gateway"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mt5_credential_must_be_an_object_with_only_the_three_fields() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([10_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    for credential in [
        json!("plain-string-credential"),
        json!({
            "url": url,
            "token": fake.token(),
            "account": fake.account_id(),
            "terminalPassword": "should-not-be-stored"
        }),
    ] {
        let created = call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": "MT5 bad credential",
                    "platform": "mt5",
                    "mode": "demo",
                    "tradingEnabled": true,
                    "credential": credential
                })),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(
            created.status(),
            StatusCode::BAD_REQUEST,
            "{}",
            text(created).await
        );
    }
}

/// 72.3 reviewer major 4: modify/cancel only succeed on an explicit
/// `accepted`; unknown or malformed answers stay unknown and keep the op
/// blocked, without changing the local book.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_modify_and_cancel_answers_do_not_mutate_the_book() {
    for (name, result) in [
        ("unknown", json!({ "outcome": "unknown" })),
        ("unparseable", json!({ "outcome": 17 })),
        ("missing", json!({})),
    ] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        let broker = Arc::new(Mutex::new(open(&fake, &url).await));
        let account = fake.account_id();
        let place_account = account.clone();
        let ack = on_wire(&broker, move |broker| {
            broker.place(
                &place_account,
                &limit_intent(1.0900),
                &format!("limit-{name}"),
            )
        })
        .await
        .expect("working order");
        let order_id = ack.order_id.clone();
        let order_id_for_modify = order_id.clone();
        fake.override_next_result("modify", result.clone());
        let modify_account = account.clone();
        let modified = on_wire(&broker, move |broker| {
            broker.modify(
                &modify_account,
                &order_id_for_modify,
                &OrderPatch {
                    stop: Some(1.0800),
                    ..Default::default()
                },
            )
        })
        .await;
        assert!(
            matches!(modified, Err(BrokerError::UnknownOutcome(_))),
            "{name}: modify answered {modified:?}"
        );
        let orders_account = account.clone();
        let lookup = order_id.clone();
        let order = on_wire(&broker, move |broker| {
            broker
                .orders(&orders_account)
                .into_iter()
                .find(|order| order.id == lookup)
                .expect("order")
        })
        .await;
        assert_eq!(order.stop, None, "{name}: local order changed: {order:?}");
        let retry_account = account.clone();
        let retry_id = order.id.clone();
        let retry = on_wire(&broker, move |broker| {
            broker.modify(
                &retry_account,
                &retry_id,
                &OrderPatch {
                    stop: Some(1.0800),
                    ..Default::default()
                },
            )
        })
        .await;
        assert!(
            matches!(retry, Err(BrokerError::UnknownOutcome(_))),
            "{name}: modify retry answered {retry:?}"
        );
        assert_eq!(
            fake.traffic()
                .iter()
                .filter(|line| line.contains("\"method\":\"modify\""))
                .count(),
            1,
            "{name}: modify was sent again"
        );

        let cancel_result = match name {
            "unknown" => json!({ "outcome": "unknown" }),
            "unparseable" => json!({ "outcome": 17 }),
            _ => json!({}),
        };
        fake.override_next_result("cancel", cancel_result);
        let cancel_account = account.clone();
        let cancel_id = order_id.clone();
        let cancelled = on_wire(&broker, move |broker| {
            broker.cancel(&cancel_account, &cancel_id)
        })
        .await;
        assert!(
            matches!(cancelled, Err(BrokerError::UnknownOutcome(_))),
            "{name}: cancel answered {cancelled:?}"
        );
        let orders_account = account.clone();
        let lookup = order_id.clone();
        let order = on_wire(&broker, move |broker| {
            broker
                .orders(&orders_account)
                .into_iter()
                .find(|order| order.id == lookup)
                .expect("order")
        })
        .await;
        assert_eq!(
            order.status,
            OrderStatus::Working,
            "{name}: local order changed: {order:?}"
        );
        let retry_account = account.clone();
        let retry_id = order_id.clone();
        let retry = on_wire(&broker, move |broker| {
            broker.cancel(&retry_account, &retry_id)
        })
        .await;
        assert!(
            matches!(retry, Err(BrokerError::UnknownOutcome(_))),
            "{name}: cancel retry answered {retry:?}"
        );
        assert_eq!(
            fake.traffic()
                .iter()
                .filter(|line| line.contains("\"method\":\"cancel\""))
                .count(),
            1,
            "{name}: cancel was sent again"
        );
    }
}

/// 72.3 reviewer major 5: a pushed disconnected event refuses writes before
/// `events()` is drained.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pushed_disconnect_refuses_orders_immediately() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    fake.emit(json!({
        "event": "disconnected",
        "reason": "terminal link lost",
        "ts": 10
    }));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let placed_account = account.clone();
    let placed = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "after-push-1",
        )
    })
    .await;
    assert!(
        matches!(placed, Err(BrokerError::Rejected(_))),
        "a pushed disconnect still allowed an order: {placed:?}"
    );
    assert_eq!(
        fake.traffic()
            .iter()
            .filter(|line| line.contains("\"method\":\"place\""))
            .count(),
        0,
        "the order was sent after the gateway disconnected"
    );
}

/// 72.3 reviewer major 6: `reconnected` alone does not re-enable trading; the
/// adapter reconnects and reconciles with snapshot and deals in `sync`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_reconnect_requires_snapshot_and_deals_before_trading() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    fake.emit(json!({
        "event": "disconnected",
        "reason": "terminal link lost",
        "ts": 10
    }));
    tokio::time::sleep(Duration::from_millis(40)).await;
    fake.emit(json!({ "event": "reconnected", "ts": 11 }));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = on_wire(&broker, |broker| broker.events()).await;
    let placed_account = account.clone();
    let before_sync = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "reconnected-1",
        )
    })
    .await;
    assert!(
        matches!(before_sync, Err(BrokerError::Rejected(_))),
        "reconnected alone enabled trading: {before_sync:?}"
    );
    assert_eq!(
        fake.traffic()
            .iter()
            .filter(|line| line.contains("\"method\":\"place\""))
            .count(),
        0
    );
    let sync_account = account.clone();
    on_wire(&broker, move |broker| broker.sync(&sync_account))
        .await
        .expect("sync after reconnect fetches snapshot and deals");
    let after_account = account.clone();
    let after_sync = on_wire(&broker, move |broker| {
        broker.place(
            &after_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "reconnected-2",
        )
    })
    .await;
    assert!(
        after_sync.is_ok(),
        "trading stays allowed after sync: {after_sync:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_reopens_a_dropped_gateway_connection() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    fake.drop_connections();
    let mut saw_disconnect = false;
    for _ in 0..50 {
        let events = on_wire(&broker, |broker| broker.events()).await;
        if events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Disconnected { .. }))
        {
            saw_disconnect = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(saw_disconnect, "the dropped connection was not reported");
    let sync_account = account.clone();
    on_wire(&broker, move |broker| broker.sync(&sync_account))
        .await
        .expect("sync reopens the gateway connection");
    let after_account = account.clone();
    let placed = on_wire(&broker, move |broker| {
        broker.place(
            &after_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "after-reopen-1",
        )
    })
    .await;
    assert!(
        placed.is_ok(),
        "trading resumes after reconnect: {placed:?}"
    );
}

/// 70.27 (3): deals after the cursor become Filled/Closed events, including a
/// position closed on the venue while the socket was down, and each deal id is
/// delivered only once even when the gateway returns the boundary timestamp.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_queues_filled_and_closed_events_from_deals_once() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let placed_account = account.clone();
    on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 1.0),
            "sync-deals-1",
        )
    })
    .await
    .expect("position opened");
    let positions_account = account.clone();
    let position_id = on_wire(&broker, move |broker| broker.positions(&positions_account))
        .await
        .into_iter()
        .next()
        .expect("one position")
        .id;
    let _ = on_wire(&broker, |broker| broker.events()).await;

    fake.drop_connections();
    let mut saw_disconnect = false;
    for _ in 0..50 {
        let events = on_wire(&broker, |broker| broker.events()).await;
        if events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Disconnected { .. }))
        {
            saw_disconnect = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(saw_disconnect, "the dropped connection was not reported");
    let closed = fake.close_at_venue(&position_id, 1.0);
    assert_eq!(
        closed.pointer("/result/outcome").and_then(Value::as_str),
        Some("accepted"),
        "{closed}"
    );

    let sync_account = account.clone();
    on_wire(&broker, move |broker| broker.sync(&sync_account))
        .await
        .expect("sync after reconnect");
    let events = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, BrokerEvent::Filled { .. })),
        "the entry execution was already emitted by place and must not repeat: {events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            BrokerEvent::Closed { position_id: id, lots, price, reason, .. }
                if id == &position_id
                    && (*lots - 1.0).abs() < 1e-9
                    && (*price - 1.1000).abs() < 1e-9
                    && *reason == oc_core::broker::CloseReason::Full
        )),
        "the closing deal did not become a Closed event: {events:?}"
    );
    let positions_account = account.clone();
    let positions = on_wire(&broker, move |broker| broker.positions(&positions_account)).await;
    assert!(
        positions.is_empty(),
        "snapshot should have no position: {positions:?}"
    );

    let second_account = account.clone();
    on_wire(&broker, move |broker| broker.sync(&second_account))
        .await
        .expect("second sync");
    let again = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        again.is_empty(),
        "deals were delivered more than once: {again:?}"
    );
}

/// 70.27 (3 reviewer): an execution already reported by place or close is the
/// same execution as the later deal with its own timestamp; sync must not emit
/// a second Filled or Closed for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync_does_not_re_deliver_an_execution_already_emitted() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let place_account = account.clone();
    on_wire(&broker, move |broker| {
        broker.place(
            &place_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 1.0),
            "sync-dedup-1",
        )
    })
    .await
    .expect("position opened");
    let first = on_wire(&broker, |broker| broker.events()).await;
    assert!(first
        .iter()
        .any(|event| matches!(event, BrokerEvent::Filled { .. })));
    let position_id = on_wire(&broker, move |broker| broker.positions(&account))
        .await
        .into_iter()
        .next()
        .expect("one position")
        .id;

    fake.shift_deal_timestamps(5);
    let sync_account = fake.account_id();
    on_wire(&broker, move |broker| broker.sync(&sync_account))
        .await
        .expect("sync");
    let after_sync = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        after_sync
            .iter()
            .all(|event| !matches!(event, BrokerEvent::Filled { .. })),
        "the entry deal was delivered again after place: {after_sync:?}"
    );

    let close_account = fake.account_id();
    let close_position = position_id.clone();
    on_wire(&broker, move |broker| {
        broker.close(
            &close_account,
            &PartClose {
                position_id: close_position,
                lots: 1.0,
            },
        )
    })
    .await
    .expect("position closed");
    let closed = on_wire(&broker, |broker| broker.events()).await;
    assert!(closed
        .iter()
        .any(|event| matches!(event, BrokerEvent::Closed { .. })));
    fake.shift_deal_timestamps(5);
    let sync_account = fake.account_id();
    on_wire(&broker, move |broker| broker.sync(&sync_account))
        .await
        .expect("sync after close");
    let after_close = on_wire(&broker, |broker| broker.events()).await;
    assert!(
        after_close
            .iter()
            .all(|event| !matches!(event, BrokerEvent::Closed { .. })),
        "the exit deal was delivered again after close: {after_close:?}"
    );
}

/// 70.27 (3 reviewer): reconciliation is the production caller of sync; the
/// events queued by sync must reach the journal, closing the trade when the
/// venue closed it while the socket was down.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconcile_scan_delivers_gateway_deal_closings_to_the_journal() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([12_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 gateway reconcile",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": url,
                    "token": fake.token(),
                    "account": fake.account_id()
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK, "{}", text(created).await);
    let created: Value = serde_json::from_str(&text(created).await).expect("created");
    let account = created["id"].as_str().expect("account id").to_owned();
    let unlock = unlock_trading(&state, &session).await;
    let mut place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "gateway-scan-close-1",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.5,
            "stop": 1.0950,
            "take": 1.1150
        })),
        Some(&format!("ocd_session={session}; ocd_trading={unlock}")),
    );
    place
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let placed = call(&state, place).await;
    assert_eq!(placed.status(), StatusCode::OK, "{}", text(placed).await);
    let position_id: String = sqlx::query_scalar(
        "SELECT external_ref FROM trades WHERE account_id = ? AND status = 'open'",
    )
    .bind(&account)
    .fetch_one(&state.pool)
    .await
    .expect("open journal trade");

    fake.drop_connections();
    tokio::time::sleep(Duration::from_millis(150)).await;
    let closed = fake.close_at_venue(&position_id, 0.5);
    assert_eq!(
        closed.pointer("/result/outcome").and_then(Value::as_str),
        Some("accepted"),
        "{closed}"
    );
    ocd::reconcile::scan(&state)
        .await
        .expect("reconciliation scan");

    let status: String =
        sqlx::query_scalar("SELECT status FROM trades WHERE account_id = ? AND external_ref = ?")
            .bind(&account)
            .bind(&position_id)
            .fetch_one(&state.pool)
            .await
            .expect("journal trade");
    assert_eq!(
        status, "closed",
        "reconcile::scan queued the closing deal but discarded the event"
    );
    let fills: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM trade_fills WHERE trade_id = \
         (SELECT id FROM trades WHERE account_id = ? AND external_ref = ?)",
    )
    .bind(&account)
    .bind(&position_id)
    .fetch_one(&state.pool)
    .await
    .expect("fills");
    assert_eq!(fills, 2, "one entry and one closing fill");
}

/// 70.27 (3 reviewer): a deal without a position id or with an implausible
/// timestamp is refused, and a deal repeated inside one response is delivered
/// once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_deal_sync_rejects_bad_identity_and_deduplicates_a_response() {
    for (name, position, ts) in [
        ("empty position", "", 1_700_000_000_i64),
        ("zero time", "dup-pos", 0),
        ("far future time", "dup-pos", 4_102_444_801),
    ] {
        let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
        let broker = Arc::new(Mutex::new(open(&fake, &url).await));
        let account = fake.account_id();
        fake.override_next_result(
            "deals",
            json!({
                "deals": [{
                    "id": "bad-deal-1",
                    "position_id": position,
                    "symbol": "EURUSD",
                    "side": "buy",
                    "kind": "entry",
                    "price": 1.1002,
                    "lots": 0.25,
                    "ts": ts
                }]
            }),
        );
        let result = on_wire(&broker, move |broker| broker.sync(&account)).await;
        assert!(result.is_err(), "{name}: a bad deal was accepted");
    }

    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    let deal = json!({
        "id": "same-deal",
        "position_id": "dup-pos",
        "symbol": "EURUSD",
        "side": "buy",
        "kind": "entry",
        "price": 1.1002,
        "lots": 0.25,
        "ts": 1_700_000_000_i64
    });
    fake.override_next_result("deals", json!({ "deals": [deal.clone(), deal] }));
    on_wire(&broker, move |broker| broker.sync(&account))
        .await
        .expect("sync");
    let events = on_wire(&broker, |broker| broker.events()).await;
    let fills = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                BrokerEvent::Filled { position_id: Some(id), .. } if id == "dup-pos"
            )
        })
        .count();
    assert_eq!(
        fills, 1,
        "the repeated deal was delivered more than once: {events:?}"
    );
}

/// 70.27 (3 reviewer): resolve_unknown Adopted when the key has no matching
/// deal but the full deal list carries the position's entry deal must not emit
/// the synthetic fill and the deal fill both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adopting_an_unknown_order_does_not_emit_its_deal_twice() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    let account = fake.account_id();
    fake.timeout_next_place(false);
    let placed_account = account.clone();
    let lost = on_wire(&broker, move |broker| {
        broker.place(
            &placed_account,
            &broker_contract::market_intent("EURUSD", Side::Buy, 0.25),
            "adopt-dup-1",
        )
    })
    .await;
    assert!(
        matches!(lost, Err(BrokerError::UnknownOutcome(_))),
        "{lost:?}"
    );
    let ts = 1_700_000_000_i64;
    fake.override_next_result(
        "snapshot",
        json!({
            "as_of": ts,
            "balance": {
                "balance": 10_000.0,
                "equity": 10_000.0,
                "margin_used": 0.0,
                "free_margin": 10_000.0,
                "unpriced": []
            },
            "positions": [{
                "id": "9001",
                "symbol": "EURUSD",
                "side": "buy",
                "lots": 0.25,
                "entry": 1.1002,
                "stop": null,
                "take": null,
                "opened_at": ts
            }],
            "orders": [{
                "id": "ord-adopt",
                "symbol": "EURUSD",
                "side": "buy",
                "kind": "market",
                "lots": 0.25,
                "price": null,
                "stop": null,
                "take": null,
                "status": "filled",
                "created_at": ts,
                "filled_at": ts,
                "idempotency_key": "adopt-dup-1"
            }]
        }),
    );
    fake.override_next_result(
        "deals",
        json!({
            "deals": [{
                "id": "deal-adopt-1",
                "client_id": "another-key",
                "order_id": "another-order",
                "position_id": "9001",
                "symbol": "EURUSD",
                "side": "buy",
                "kind": "entry",
                "price": 1.1002,
                "lots": 0.25,
                "ts": ts
            }]
        }),
    );
    let adopted_account = account.clone();
    let adopted = on_wire(&broker, move |broker| {
        broker.resolve_unknown(
            &adopted_account,
            "adopt-dup-1",
            oc_core::broker::UnknownResolution::Adopted,
        )
    })
    .await;
    assert!(adopted.is_ok(), "{adopted:?}");
    let events = on_wire(&broker, |broker| broker.events()).await;
    let fills = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                BrokerEvent::Filled { position_id: Some(id), .. } if id == "9001"
            )
        })
        .count();
    assert_eq!(
        fills, 1,
        "adoption emitted both the synthetic fill and the deal: {events:?}"
    );
}

/// 72.3 reviewer major 8: the schema discriminates method/event payloads and
/// includes `unknown` on modify/cancel responses.
#[test]
fn the_gateway_protocol_schema_discriminates_methods_responses_and_events() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/gateway-v1.schema.json");
    let text = std::fs::read_to_string(&path).expect("docs/gateway-v1.schema.json must exist");
    let schema: Value = serde_json::from_str(&text).expect("valid JSON schema");
    let top = schema["oneOf"].as_array().expect("top-level oneOf");
    assert_eq!(top.len(), 3, "request, response and event branches");
    let request_refs: Vec<&str> = top[0]["oneOf"]
        .as_array()
        .expect("request branch oneOf")
        .iter()
        .filter_map(|row| row["$ref"].as_str())
        .collect();
    for method in [
        "hello", "snapshot", "symbols", "place", "modify", "cancel", "close", "deals", "candles",
        "ticks",
    ] {
        let expected = format!("#/$defs/{method}/request");
        assert!(
            request_refs.contains(&expected.as_str()),
            "top-level request branch misses {expected}: {request_refs:?}"
        );
    }
    let result_refs: Vec<&str> = schema
        .pointer("/$defs/resultResponse/properties/result/anyOf")
        .and_then(Value::as_array)
        .expect("result response matches method result schemas")
        .iter()
        .filter_map(|row| row["$ref"].as_str())
        .collect();
    for method in [
        "hello", "snapshot", "symbols", "place", "modify", "cancel", "close", "deals", "candles",
        "ticks",
    ] {
        let expected = format!("#/$defs/{method}/response");
        assert!(
            result_refs.contains(&expected.as_str()),
            "response branch misses {expected}: {result_refs:?}"
        );
    }
    assert_eq!(
        schema.pointer("/$defs/errorResponse/required"),
        Some(&json!(["id", "ok", "error"]))
    );
    let deal_required = schema
        .pointer("/$defs/deal/required")
        .and_then(Value::as_array)
        .expect("deal required fields");
    assert!(
        deal_required.iter().any(|field| field == "id"),
        "deal schema misses the required deal id: {deal_required:?}"
    );
    let event_refs: Vec<&str> = top[2]["oneOf"]
        .as_array()
        .expect("event branch oneOf")
        .iter()
        .filter_map(|row| row["$ref"].as_str())
        .collect();
    for event in [
        "fill",
        "closeEvent",
        "reject",
        "orderChanged",
        "positionChanged",
        "disconnected",
        "reconnected",
        "heartbeat",
    ] {
        let expected = format!("#/$defs/{event}");
        assert!(
            event_refs.contains(&expected.as_str()),
            "top-level event branch misses {expected}: {event_refs:?}"
        );
        assert_eq!(
            schema.pointer(&format!("/$defs/{event}/additionalProperties")),
            Some(&json!(false)),
            "{event} must reject unknown fields"
        );
    }
    for method in ["modify", "cancel"] {
        let outcomes = schema
            .pointer(&format!("/$defs/{method}/response/properties/outcome/enum"))
            .and_then(Value::as_array)
            .expect("outcome enum");
        assert!(
            outcomes.iter().any(|value| value == "unknown"),
            "{method} outcomes miss unknown: {outcomes:?}"
        );
    }
}

/// 72.3 reviewer major 9: zero tick value/grid and duplicate symbols are
/// refused when the gateway announces its symbols.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_symbol_specs_need_a_positive_grid_and_unique_names() {
    let mut zero_step = gateway_symbol("EURUSD");
    zero_step["lot_step"] = json!(0.0);
    let mut zero_tick_value = gateway_symbol("EURUSD");
    zero_tick_value["tick_value"] = json!(0.0);
    let duplicate = vec![gateway_symbol("EURUSD"), gateway_symbol("eurusd")];
    for (name, symbols) in [
        ("zero lot_step", vec![zero_step]),
        ("zero tick_value", vec![zero_tick_value]),
        ("duplicate symbol", duplicate),
    ] {
        let fake = FakeGateway::new(AccountingMode::Hedging);
        fake.set_symbols(symbols);
        let (fake, url) = FakeGateway::serve(fake).await;
        let result = GatewayBroker::open(
            &credentials(&fake, &url),
            &ocd::net::Route::direct(),
            Duration::from_millis(250),
            "demo",
            None,
        )
        .await;
        assert!(result.is_err(), "{name}: the gateway opened anyway");
    }
}

/// 72.3 reviewer minor 10: absent or non-integer hello versions are the one
/// named protocol version error too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_non_integer_hello_version_is_a_version_mismatch() {
    for version in [Value::Null, json!("1"), json!(1.5)] {
        let (fake, url) = FakeGateway::serve(FakeGateway::with_version_value(
            AccountingMode::Hedging,
            version,
        ))
        .await;
        let error = GatewayBroker::open(
            &credentials(&fake, &url),
            &ocd::net::Route::direct(),
            Duration::from_millis(250),
            "demo",
            None,
        )
        .await
        .err()
        .expect("a bad hello version is refused");
        assert!(
            matches!(error, BrokerError::ProtocolVersionMismatch { .. }),
            "{error:?}"
        );
    }
}

#[test]
fn gateway_token_types_and_requests_redact_debug_output() {
    let hello = oc_core::gateway::HelloParams {
        version: 1,
        token: "debug-token-SECRET-11".to_owned(),
    };
    assert!(
        !format!("{hello:?}").contains("debug-token-SECRET-11"),
        "hello debug leaked the token"
    );
    let request = oc_core::gateway::Request {
        method: "hello".to_owned(),
        id: 1,
        params: json!({ "token": "debug-token-SECRET-11" }),
    };
    assert!(
        !format!("{request:?}").contains("debug-token-SECRET-11"),
        "request debug leaked the token"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_echoed_token_never_reaches_the_error() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    fake.echo_token_on_auth();
    let wrong = GatewayCredentials {
        url,
        token: "echoed-token-SECRET-22".to_owned(),
        account: fake.account_id(),
    };
    let error = GatewayBroker::open(
        &wrong,
        &ocd::net::Route::direct(),
        Duration::from_millis(250),
        "demo",
        None,
    )
    .await
    .err()
    .expect("a wrong token is refused");
    let shown = format!("{error} {error:?}");
    assert!(
        !shown.contains("echoed-token-SECRET-22"),
        "the gateway echoed the token into the error: {shown}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_connection_reports_a_dropped_gateway() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let broker = Arc::new(Mutex::new(open(&fake, &url).await));
    fake.drop_connections();
    let mut dropped = false;
    for _ in 0..50 {
        let events = on_wire(&broker, |broker| broker.events()).await;
        if events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Disconnected { .. }))
        {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(dropped, "drop was not reported");
    let tested = on_wire(&broker, |broker| broker.test_connection()).await;
    assert!(tested.is_err(), "a dropped gateway reported healthy");
}

/// 70.27 (4): plaintext `ws://` carries the hello token, so it is refused
/// except to loopback or a private network in the owner's setting, and no URL
/// with embedded credentials is ever accepted.
#[tokio::test]
async fn gateway_ws_url_requires_loopback_or_owner_private_network_and_no_embedded_credentials() {
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([13_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    let private = format!("{}.{}.{}.{}", 172, 25, 4, 5);
    let cases = [
        (format!("ws://{private}:5000"), "insecure_gateway_url"),
        (
            "ws://example.invalid:5000".to_owned(),
            "insecure_gateway_url",
        ),
        (
            "ws://user:pass@127.0.0.1:5000".to_owned(),
            "gateway_url_credentials",
        ),
        (
            "wss://user:pass@example.invalid:5000".to_owned(),
            "gateway_url_credentials",
        ),
    ];
    for (index, (url, code)) in cases.iter().enumerate() {
        let created = call(
            &state,
            request(
                Method::POST,
                "/api/accounts",
                Some(json!({
                    "label": format!("MT5 bad url {index}"),
                    "platform": "mt5",
                    "mode": "demo",
                    "tradingEnabled": true,
                    "credential": { "url": url, "token": "gw-token", "account": "gw-1" }
                })),
                Some(&cookie),
            ),
        )
        .await;
        let status = created.status();
        let body_text = text(created).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "case {index}: {body_text}");
        let body: Value = serde_json::from_str(&body_text).expect("error body");
        let error_text = format!(
            "{} {}",
            body["error"]["code"].as_str().unwrap_or_default(),
            body["error"]["message"].as_str().unwrap_or_default()
        );
        assert!(
            error_text.contains(code),
            "case {index}: expected {code}, got {body_text}"
        );
    }

    let cidr = format!("{}.{}.{}.{}/16", 172, 25, 0, 0);
    let open_pool = db::open_memory().await.expect("db");
    let open_store = Arc::new(SecretStore::for_tests([14_u8; 32], open_pool.clone()));
    let open_only = AppState::new(open_pool, "secret")
        .with_secrets(Some(open_store))
        .with_open_nets(cidr.clone());
    let session = login(&open_only).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &open_only,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 open-nets-only url",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": format!("ws://{private}:5000"),
                    "token": "gw-token",
                    "account": "gw-1"
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    let status = created.status();
    let body_text = text(created).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "OCD_OPEN_NETS must not allow a plaintext gateway: {body_text}"
    );
    assert!(
        body_text.contains("insecure_gateway_url"),
        "expected insecure_gateway_url: {body_text}"
    );

    let allowed_pool = db::open_memory().await.expect("db");
    let allowed_store = Arc::new(SecretStore::for_tests([15_u8; 32], allowed_pool.clone()));
    std::env::set_var("OCD_GATEWAY_PLAIN_NETS", &cidr);
    let allowed = AppState::new(allowed_pool, "secret").with_secrets(Some(allowed_store));
    std::env::remove_var("OCD_GATEWAY_PLAIN_NETS");
    let session = login(&allowed).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &allowed,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 plain gateway url",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": format!("ws://{private}:5000"),
                    "token": "gw-token",
                    "account": "gw-1"
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    let status = created.status();
    let body_text = text(created).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "OCD_GATEWAY_PLAIN_NETS allows the plaintext gateway: {body_text}"
    );

    let client = call(
        &allowed,
        request_as_peer(&private, Method::GET, "/api/me", None, None),
    )
    .await;
    assert_eq!(
        client.status(),
        StatusCode::UNAUTHORIZED,
        "a client on OCD_GATEWAY_PLAIN_NETS still needs a cookie"
    );

    let loopback_pool = db::open_memory().await.expect("db");
    let loopback_store = Arc::new(SecretStore::for_tests([16_u8; 32], loopback_pool.clone()));
    let loopback = AppState::new(loopback_pool, "secret").with_secrets(Some(loopback_store));
    let session = login(&loopback).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &loopback,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 loopback url",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": "ws://127.0.0.1:5000",
                    "token": "gw-token",
                    "account": "gw-1"
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    let status = created.status();
    let body_text = text(created).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "loopback stays allowed without either network setting: {body_text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_open_names_an_insecure_ws_url_before_dialing() {
    let credentials = GatewayCredentials {
        url: "ws://example.invalid:5000".to_owned(),
        token: "gw-token-SECRET".to_owned(),
        account: "gw-1".to_owned(),
    };
    let error = GatewayBroker::open(
        &credentials,
        &ocd::net::Route::direct(),
        Duration::from_millis(50),
        "demo",
        None,
    )
    .await
    .err()
    .expect("a public ws:// URL is refused");
    assert!(
        error.to_string().contains("insecure_gateway_url"),
        "the error must name the refusal: {error}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn platform_label_mt5_selects_the_gateway_broker() {
    let (fake, url) = FakeGateway::start(AccountingMode::Hedging).await;
    let pool = db::open_memory().await.expect("db");
    let store = Arc::new(SecretStore::for_tests([7_u8; 32], pool.clone()));
    let state = AppState::new(pool, "secret").with_secrets(Some(store));
    let session = login(&state).await;
    let cookie = format!("ocd_session={session}");
    let created = call(
        &state,
        request(
            Method::POST,
            "/api/accounts",
            Some(json!({
                "label": "MT5 gateway demo",
                "platform": "mt5",
                "mode": "demo",
                "tradingEnabled": true,
                "credential": {
                    "url": url,
                    "token": fake.token(),
                    "account": fake.account_id()
                }
            })),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK, "{}", text(created).await);
    let created: Value = serde_json::from_str(&text(created).await).expect("created");
    let account = created["id"].as_str().expect("account id").to_owned();

    let tested = call(
        &state,
        request(
            Method::POST,
            &format!("/api/accounts/{account}/test"),
            None,
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(tested.status(), StatusCode::OK);
    let tested: Value = serde_json::from_str(&text(tested).await).expect("test result");
    assert_eq!(tested["ok"], json!(true), "{tested}");
    assert!(
        fake.saw_method("hello"),
        "mt5 probe did not open the gateway"
    );

    let unlock = unlock_trading(&state, &session).await;
    let place = request(
        Method::POST,
        "/api/trading/orders",
        Some(json!({
            "idempotencyKey": "mt5-route-1",
            "symbol": "EURUSD",
            "side": "buy",
            "kind": "market",
            "lots": 0.5,
            "stop": 1.0950,
            "take": 1.1150
        })),
        Some(&format!("ocd_session={session}; ocd_trading={unlock}")),
    );
    let mut place = place;
    place
        .headers_mut()
        .insert("x-ocd-account", account.parse().expect("header"));
    let placed = call(&state, place).await;
    let status = placed.status();
    let body = text(placed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let placed: Value = serde_json::from_str(&body).expect("placed");
    assert_eq!(placed["order"]["status"], json!("filled"));
    assert!(
        fake.saw_method("place"),
        "mt5 route did not send place to the gateway"
    );
    assert!(fake
        .traffic_text()
        .contains("\"client_id\":\"mt5-route-1\""));
    let symbol: String = sqlx::query_scalar(
        "SELECT symbol FROM trades WHERE account_id = ? ORDER BY opened_at DESC LIMIT 1",
    )
    .bind(&account)
    .fetch_optional(&state.pool)
    .await
    .expect("trades")
    .unwrap_or_default();
    assert_eq!(symbol, "EURUSD");
}

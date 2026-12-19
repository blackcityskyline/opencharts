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
    AccountingMode, BrokerAdapter, BrokerError, BrokerEvent, Delivery, OrderStatus, Side,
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
        false,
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
        false,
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
        false,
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

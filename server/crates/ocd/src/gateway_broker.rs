//! 72.3 — `GatewayBroker`: a `BrokerAdapter` over the broker gateway protocol
//! v1 (`docs/design/BROKER_GATEWAY.md` §2–§5, `docs/gateway-v1.schema.json`).
//!
//! One WebSocket per gateway. Requests carry an `id`; the reader task routes
//! answers back to the waiting call and queues id-less events. Every write is
//! bounded by a timeout; a lost answer leaves the order `unknown` and never
//! retries it. Gateway answers are untrusted input: prices and lots are checked
//! against the gateway's own symbol specs before anything touches the book.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex as StdMutex,
    },
    time::Duration,
};

use futures_util::{
    stream::{SplitSink, SplitStream},
    SinkExt, StreamExt,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};
use tokio_tungstenite::tungstenite::Message;

use oc_core::{
    broker::{
        Account, AccountingMode, Balance, BrokerAdapter, BrokerError, BrokerEvent, Capabilities,
        CloseReason, Deal, Delivery, Order, OrderIntent, OrderPatch, OrderStatus, PartClose,
        PlaceAck, Position, RateLimits, UnknownResolution,
    },
    gateway::{
        fill_kind, CancelParams, CloseParams, CloseResult, DealsParams, DealsResult, GatewayDeal,
        GatewayEnvironment, GatewayEvent, GatewaySpecs, HelloAccount, HelloParams, HelloResult,
        ModifyParams, PlaceParams, PlaceResult, Request, SnapshotParams, SnapshotResult,
        SymbolsResult, PROTOCOL_VERSION,
    },
    journal::{FillKind, SymbolSpec},
};

use crate::{
    ctrader_broker::UnknownStore,
    net::{Route, Socket},
};

/// The gateway credential kept in the account's secret: address, gateway token
/// and which gateway account this `ocd` account trades.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub struct GatewayCredentials {
    pub url: String,
    pub token: String,
    pub account: String,
}

impl std::fmt::Debug for GatewayCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayCredentials")
            .field("url", &self.url)
            .field("token", &"[redacted]")
            .field("account", &self.account)
            .finish()
    }
}

/// 70.27 (4) / 70.28: the hello carries the gateway token, so plaintext `ws://`
/// is allowed only to loopback or a host the owner listed in
/// `OCD_GATEWAY_PLAIN_NETS` (not `OCD_OPEN_NETS`, which only grants login-free
/// clients). A URL with embedded credentials is never accepted. The messages
/// never echo the URL or its token.
pub(crate) fn validate_gateway_url(
    url: &str,
    allowed_nets: &str,
) -> Result<(), (&'static str, &'static str)> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| ("invalid_gateway_url", "the gateway URL could not be parsed"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err((
            "gateway_url_credentials",
            "the gateway URL must not contain credentials",
        ));
    }
    match parsed.scheme() {
        "wss" => Ok(()),
        "ws" => {
            let host = parsed.host_str().unwrap_or_default();
            let ip = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<std::net::IpAddr>()
                .ok()
                .map(|ip| match ip {
                    std::net::IpAddr::V6(v6) => v6
                        .to_ipv4_mapped()
                        .map(std::net::IpAddr::V4)
                        .unwrap_or(std::net::IpAddr::V6(v6)),
                    v4 => v4,
                })
                .or_else(|| {
                    host.eq_ignore_ascii_case("localhost")
                        .then_some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
                });
            let allowed = ip
                .is_some_and(|ip| ip.is_loopback() || crate::auth::nets_contain(allowed_nets, ip));
            if allowed {
                Ok(())
            } else {
                Err((
                    "insecure_gateway_url",
                    "ws:// is allowed only to loopback or a network in OCD_GATEWAY_PLAIN_NETS; use wss://",
                ))
            }
        }
        _ => Err((
            "invalid_gateway_url",
            "the gateway URL must use wss:// or ws://",
        )),
    }
}

impl GatewayCredentials {
    pub fn from_fields(fields: &Map<String, Value>) -> Result<Self, String> {
        for key in fields.keys() {
            if !matches!(key.as_str(), "url" | "token" | "account") {
                return Err(format!(
                    "the gateway credential has an unknown field {key:?}"
                ));
            }
        }
        let field = |name: &str| {
            fields
                .get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("the gateway credential needs a non-empty {name}"))
        };
        Ok(Self {
            url: field("url")?,
            token: field("token")?,
            account: field("account")?,
        })
    }
}

/// One idempotency key's answer and the intent it belongs to.
#[derive(Clone)]
struct Seen {
    ack: PlaceAck,
    intent: OrderIntent,
}

type Pending = StdMutex<
    HashMap<
        u64,
        (
            bool,
            tokio::sync::oneshot::Sender<Result<Value, BrokerError>>,
        ),
    >,
>;

struct Shared {
    writer: tokio::sync::Mutex<SplitSink<Socket, Message>>,
    pending: Pending,
    next_id: AtomicU64,
    connected: AtomicBool,
    /// Raw id-less frames the reader received, awaiting conversion on `events`.
    incoming: StdMutex<Vec<Value>>,
}

/// One execution already emitted from an immediate answer or live event,
/// remembered so a later deal with another timestamp is not delivered twice.
#[derive(Debug, Clone)]
struct EmittedExecution {
    position_id: Option<String>,
    order_id: Option<String>,
    close: bool,
    lots: f64,
    price: f64,
}

pub struct GatewayBroker {
    shared: Arc<Shared>,
    reader: tokio::task::JoinHandle<()>,
    handle: tokio::runtime::Handle,
    timeout: Duration,
    account: Account,
    accounts: Vec<Account>,
    capabilities: Capabilities,
    specs: GatewaySpecs,
    balance: Option<Balance>,
    positions: Vec<Position>,
    orders: Vec<Order>,
    events: Vec<BrokerEvent>,
    seen: HashMap<String, Seen>,
    unknown: HashMap<String, OrderIntent>,
    unknown_ops: HashSet<String>,
    unknown_store: Option<UnknownStore>,
    /// The owner's account mode label (`demo`/`live`/`prop`), rechecked on
    /// reconnect against the gateway's environment.
    label: String,
    credentials: GatewayCredentials,
    route: Route,
    deals_since: i64,
    delivered_deals: HashMap<String, i64>,
    emitted_executions: Vec<EmittedExecution>,
}

impl Drop for GatewayBroker {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(1)
}

fn is_write(method: &str) -> bool {
    matches!(method, "place" | "modify" | "cancel" | "close")
}

fn short_message(message: &str) -> String {
    const LIMIT: usize = 400;
    if message.chars().count() <= LIMIT {
        message.to_owned()
    } else {
        let mut short: String = message.chars().take(LIMIT).collect();
        short.push_str("...");
        short
    }
}

fn redact_error(error: BrokerError, secret: &str) -> BrokerError {
    if secret.is_empty() {
        return error;
    }
    let clean = |text: String| text.replace(secret, "[redacted]");
    match error {
        BrokerError::Rejected(reason) => BrokerError::Rejected(clean(reason)),
        BrokerError::ReadOnly(reason) => BrokerError::ReadOnly(clean(reason)),
        BrokerError::Auth(reason) => BrokerError::Auth(clean(reason)),
        BrokerError::UnknownOutcome(reason) => BrokerError::UnknownOutcome(clean(reason)),
        other => other,
    }
}

fn error_from_value(value: &Value) -> BrokerError {
    let code = value
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("rejected");
    let message = short_message(
        value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("the gateway refused the request"),
    );
    match code {
        "auth" => BrokerError::Auth(message),
        "idempotency_reuse_mismatch" => BrokerError::IdempotencyReuseMismatch,
        "not_supported" => BrokerError::NotSupported,
        "unknown_order" => BrokerError::UnknownOrder,
        "unknown_account" => BrokerError::UnknownAccount,
        _ => BrokerError::Rejected(format!("{code}: {message}")),
    }
}

async fn request_async(
    shared: &Arc<Shared>,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, BrokerError> {
    let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let write = is_write(method);
    shared
        .pending
        .lock()
        .expect("pending lock")
        .insert(id, (write, sender));
    let request = Request {
        method: method.to_owned(),
        id,
        params,
    };
    let text = match serde_json::to_string(&request) {
        Ok(text) => text,
        Err(_) => {
            shared.pending.lock().expect("pending lock").remove(&id);
            return Err(BrokerError::Rejected(
                "the gateway request could not be encoded".to_owned(),
            ));
        }
    };
    enum Exchange {
        SendFailed,
        Sent(Result<Result<Value, BrokerError>, tokio::sync::oneshot::error::RecvError>),
    }
    let exchange = async {
        let mut writer = shared.writer.lock().await;
        if writer.send(Message::Text(text.into())).await.is_err() {
            return Exchange::SendFailed;
        }
        Exchange::Sent(receiver.await)
    };
    let outcome = match tokio::time::timeout(timeout, exchange).await {
        Ok(outcome) => outcome,
        Err(_) => {
            shared.pending.lock().expect("pending lock").remove(&id);
            return Err(if write {
                BrokerError::UnknownOutcome(format!("the gateway did not answer {method} in time"))
            } else {
                BrokerError::Rejected(format!("the gateway did not answer {method} in time"))
            });
        }
    };
    match outcome {
        Exchange::SendFailed => {
            shared.pending.lock().expect("pending lock").remove(&id);
            Err(if write {
                BrokerError::UnknownOutcome(
                    "the gateway connection failed before the request was answered".to_owned(),
                )
            } else {
                BrokerError::Rejected("could not send to the gateway".to_owned())
            })
        }
        Exchange::Sent(Ok(Ok(value))) => Ok(value),
        Exchange::Sent(Ok(Err(error))) => Err(error),
        Exchange::Sent(Err(_)) => {
            shared.pending.lock().expect("pending lock").remove(&id);
            Err(if write {
                BrokerError::UnknownOutcome(
                    "the gateway connection closed before answering".to_owned(),
                )
            } else {
                BrokerError::Rejected("the gateway connection closed before answering".to_owned())
            })
        }
    }
}

/// A malformed answer (for example `1e999`) no longer parses as JSON, but a
/// response still names its request id; route the refusal instead of waiting
/// out the request timeout.
fn response_id_hint(text: &str) -> Option<u64> {
    let index = text.find("\"id\"")?;
    let rest = text[index + 4..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

async fn read_loop(mut stream: SplitStream<Socket>, shared: Arc<Shared>) {
    loop {
        match stream.next().await {
            Some(Ok(Message::Text(text))) => {
                let value = match serde_json::from_str::<Value>(&text) {
                    Ok(value) => value,
                    Err(_) => {
                        if let Some(id) = response_id_hint(&text) {
                            let waiting = shared.pending.lock().expect("pending lock").remove(&id);
                            if let Some((write, sender)) = waiting {
                                let error = if write {
                                    BrokerError::UnknownOutcome(
                                        "the gateway sent a malformed answer".to_owned(),
                                    )
                                } else {
                                    BrokerError::Rejected(
                                        "the gateway sent a malformed answer".to_owned(),
                                    )
                                };
                                let _ = sender.send(Err(error));
                            }
                        }
                        continue;
                    }
                };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    let waiting = shared.pending.lock().expect("pending lock").remove(&id);
                    if let Some((write, sender)) = waiting {
                        let malformed = || {
                            if write {
                                BrokerError::UnknownOutcome(
                                    "the gateway sent a malformed answer".to_owned(),
                                )
                            } else {
                                BrokerError::Rejected(
                                    "the gateway sent a malformed answer".to_owned(),
                                )
                            }
                        };
                        let answer = match value.get("ok").and_then(Value::as_bool) {
                            Some(true) => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
                            Some(false)
                                if value
                                    .pointer("/error/code")
                                    .and_then(Value::as_str)
                                    .is_some()
                                    && value
                                        .pointer("/error/message")
                                        .and_then(Value::as_str)
                                        .is_some() =>
                            {
                                Err(error_from_value(&value))
                            }
                            _ => Err(malformed()),
                        };
                        let _ = sender.send(answer);
                    }
                } else if value.get("event").is_some() {
                    if value.get("event").and_then(Value::as_str) == Some("disconnected") {
                        shared.connected.store(false, Ordering::SeqCst);
                    }
                    shared.incoming.lock().expect("incoming lock").push(value);
                }
            }
            Some(Ok(Message::Close(_))) | None => break,
            Some(Ok(_)) => continue,
            Some(Err(_)) => break,
        }
    }
    let was_connected = shared.connected.swap(false, Ordering::SeqCst);
    {
        let mut pending = shared.pending.lock().expect("pending lock");
        for (_, (write, sender)) in pending.drain() {
            let _ = sender.send(Err(if write {
                BrokerError::UnknownOutcome(
                    "the gateway connection closed before answering".to_owned(),
                )
            } else {
                BrokerError::Rejected("the gateway connection closed before answering".to_owned())
            }));
        }
    }
    if was_connected {
        shared.incoming.lock().expect("incoming lock").push(json!({
            "event": "disconnected",
            "reason": "the gateway connection closed",
            "ts": now_seconds()
        }));
    }
}

fn parse<T: DeserializeOwned>(value: Value, what: &str) -> Result<T, BrokerError> {
    serde_json::from_value(value)
        .map_err(|_| BrokerError::Rejected(format!("the gateway sent a malformed {what} answer")))
}

async fn dial(
    credentials: &GatewayCredentials,
    route: &Route,
) -> Result<(Arc<Shared>, tokio::task::JoinHandle<()>), BrokerError> {
    let socket = route
        .websocket(&credentials.url)
        .await
        .map_err(|_| BrokerError::Rejected("could not open the gateway WebSocket".to_owned()))?;
    let (sink, stream) = socket.split();
    let shared = Arc::new(Shared {
        writer: tokio::sync::Mutex::new(sink),
        pending: StdMutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
        connected: AtomicBool::new(true),
        incoming: StdMutex::new(Vec::new()),
    });
    let reader = tokio::spawn(read_loop(stream, shared.clone()));
    Ok((shared, reader))
}

struct Handshake {
    account: Account,
    accounts: Vec<Account>,
    capabilities: Capabilities,
    specs: GatewaySpecs,
    snapshot: SnapshotResult,
}

async fn handshake(
    shared: &Arc<Shared>,
    credentials: &GatewayCredentials,
    timeout: Duration,
    label: &str,
) -> Result<Handshake, BrokerError> {
    let hello = request_async(
        shared,
        "hello",
        serde_json::to_value(HelloParams {
            version: PROTOCOL_VERSION,
            token: credentials.token.clone(),
        })
        .map_err(|_| BrokerError::Rejected("the gateway hello could not be encoded".to_owned()))?,
        timeout,
    )
    .await?;
    let got_version = match hello.get("version") {
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(u32::MAX),
        None | Some(Value::Null) => 0,
        Some(_) => u32::MAX,
    };
    if got_version != PROTOCOL_VERSION {
        return Err(BrokerError::ProtocolVersionMismatch {
            expected: PROTOCOL_VERSION,
            got: got_version,
        });
    }
    let hello: HelloResult = parse(hello, "hello")?;
    if hello.version != PROTOCOL_VERSION {
        return Err(BrokerError::ProtocolVersionMismatch {
            expected: PROTOCOL_VERSION,
            got: hello.version,
        });
    }
    let chosen_raw = hello
        .accounts
        .iter()
        .find(|row| row.id == credentials.account)
        .cloned()
        .ok_or(BrokerError::UnknownAccount)?;
    if GatewayEnvironment::for_label(label) != Some(chosen_raw.environment) {
        return Err(BrokerError::EnvironmentMismatch {
            label: label.to_owned(),
            environment: chosen_raw.environment.as_str().to_owned(),
        });
    }
    let read_only = label != "demo" || chosen_raw.environment != GatewayEnvironment::Demo;
    let capabilities = capabilities_of(chosen_raw.mode, &chosen_raw, read_only);
    let accounts: Vec<Account> = hello
        .accounts
        .into_iter()
        .map(|row| Account {
            id: row.id,
            label: row.label,
            currency: row.currency,
            mode: row.mode,
        })
        .collect();
    let account = Account {
        id: chosen_raw.id,
        label: chosen_raw.label,
        currency: chosen_raw.currency,
        mode: chosen_raw.mode,
    };
    let account_id = account.id.clone();

    let symbols =
        request_async(shared, "symbols", json!({ "account": account_id }), timeout).await?;
    let symbols: SymbolsResult = parse(symbols, "symbols")?;
    let specs = GatewaySpecs::new(symbols.symbols)?;

    let snapshot = request_async(
        shared,
        "snapshot",
        serde_json::to_value(SnapshotParams {
            account: account_id.clone(),
        })
        .map_err(|_| {
            BrokerError::Rejected("the gateway snapshot could not be encoded".to_owned())
        })?,
        timeout,
    )
    .await?;
    let snapshot: SnapshotResult = parse(snapshot, "snapshot")?;
    specs.check_snapshot(&snapshot)?;
    Ok(Handshake {
        account,
        accounts,
        capabilities,
        specs,
        snapshot,
    })
}

impl GatewayBroker {
    /// Open one gateway session: hello (version and token), the account's
    /// symbols and its first snapshot. A wrong protocol version is one named
    /// error before anything else is read.
    pub async fn open(
        credentials: &GatewayCredentials,
        route: &Route,
        timeout: Duration,
        label: &str,
        unknown_store: Option<UnknownStore>,
    ) -> Result<Self, BrokerError> {
        Self::open_with_nets(credentials, route, timeout, label, unknown_store, "").await
    }

    /// The same open with the owner's plaintext gateway networks
    /// (`OCD_GATEWAY_PLAIN_NETS`); loopback is always allowed for `ws://`.
    pub async fn open_with_nets(
        credentials: &GatewayCredentials,
        route: &Route,
        timeout: Duration,
        label: &str,
        unknown_store: Option<UnknownStore>,
        allowed_nets: &str,
    ) -> Result<Self, BrokerError> {
        validate_gateway_url(&credentials.url, allowed_nets)
            .map_err(|(code, message)| BrokerError::Rejected(format!("{code}: {message}")))?;
        let handle = tokio::runtime::Handle::try_current().map_err(|_| {
            BrokerError::Rejected("the gateway order adapter needs a runtime".to_owned())
        })?;
        let (shared, reader) = dial(credentials, route).await?;
        let handshake = handshake(&shared, credentials, timeout, label).await;
        let Handshake {
            account,
            accounts,
            capabilities,
            specs,
            snapshot,
        } = match handshake {
            Ok(value) => value,
            Err(error) => {
                reader.abort();
                return Err(redact_error(error, &credentials.token));
            }
        };
        let mut broker = Self {
            shared,
            reader,
            handle,
            timeout,
            account,
            accounts,
            capabilities,
            specs,
            balance: Some(snapshot.balance),
            positions: snapshot.positions,
            orders: snapshot.orders,
            events: Vec::new(),
            seen: HashMap::new(),
            unknown: HashMap::new(),
            unknown_ops: HashSet::new(),
            unknown_store,
            label: label.to_owned(),
            credentials: credentials.clone(),
            route: route.clone(),
            deals_since: 0,
            delivered_deals: HashMap::new(),
            emitted_executions: Vec::new(),
        };
        if let Some(store) = &broker.unknown_store {
            let rows: Vec<(String, String, String, Option<String>, i64)> = sqlx::query_as(
                "SELECT client_order_id, state, intent_json, ack_json, created_at \
                 FROM broker_unknown_orders WHERE account_id = ? ORDER BY created_at",
            )
            .bind(&store.account_id)
            .fetch_all(&store.pool)
            .await
            .map_err(|error| {
                BrokerError::Rejected(format!("could not restore broker unknown orders: {error}"))
            })?;
            for (key, state, intent_json, ack_json, created_at) in rows {
                let Ok(intent) = serde_json::from_str::<OrderIntent>(&intent_json) else {
                    continue;
                };
                match state.as_str() {
                    "unknown" => {
                        broker.unknown.insert(key.clone(), intent.clone());
                        if !broker.orders.iter().any(|row| {
                            row.idempotency_key == key && row.status == OrderStatus::Unknown
                        }) {
                            broker.orders.push(unknown_order(&key, &intent, created_at));
                        }
                    }
                    "seen" => {
                        if let Some(ack) = ack_json
                            .as_deref()
                            .and_then(|json| serde_json::from_str::<PlaceAck>(json).ok())
                        {
                            broker.seen.insert(key, Seen { ack, intent });
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(broker)
    }

    fn reconnect(&mut self) -> Result<(), BrokerError> {
        let credentials = self.credentials.clone();
        let route = self.route.clone();
        let timeout = self.timeout;
        let label = self.label.clone();
        let expected_account = self.account.id.clone();
        let token = self.credentials.token.clone();
        let (shared, reader, result) = self
            .run(async move {
                let (shared, reader) = dial(&credentials, &route).await?;
                let result = handshake(&shared, &credentials, timeout, &label).await;
                match result {
                    Ok(value) => Ok((shared, reader, value)),
                    Err(error) => {
                        reader.abort();
                        Err(error)
                    }
                }
            })
            .map_err(|error| redact_error(error, &token))?;
        if result.account.id != expected_account {
            reader.abort();
            return Err(BrokerError::Rejected(
                "the gateway reconnected as another account".to_owned(),
            ));
        }
        self.reader.abort();
        self.shared = shared;
        self.reader = reader;
        self.account = result.account;
        self.accounts = result.accounts;
        self.capabilities = result.capabilities;
        self.specs = result.specs;
        self.shared.connected.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn own(&self, account: &str) -> Result<(), BrokerError> {
        if account == self.account.id {
            Ok(())
        } else {
            Err(BrokerError::UnknownAccount)
        }
    }

    fn writable(&self) -> Result<(), BrokerError> {
        if self.capabilities.read_only {
            return Err(BrokerError::ReadOnly(
                "a non-demo gateway account stays read-only until 57.7".to_owned(),
            ));
        }
        Ok(())
    }

    fn run<T>(&self, future: impl std::future::Future<Output = T>) -> T {
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| self.handle.block_on(future))
        } else {
            self.handle.block_on(future)
        }
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, BrokerError> {
        let shared = self.shared.clone();
        let method = method.to_owned();
        let timeout = self.timeout;
        let result =
            self.run(async move { request_async(&shared, &method, params, timeout).await });
        result.map_err(|error| redact_error(error, &self.credentials.token))
    }

    fn persist_unknown(&self, key: &str, intent: &OrderIntent) -> Result<(), BrokerError> {
        let Some(store) = self.unknown_store.clone() else {
            return Ok(());
        };
        let intent_json = serde_json::to_string(intent)
            .map_err(|error| BrokerError::Rejected(format!("could not encode order: {error}")))?;
        let key = key.to_owned();
        let created_at = now_seconds();
        self.run(async move {
            sqlx::query(
                "INSERT INTO broker_unknown_orders \
                   (account_id, client_order_id, state, intent_json, ack_json, created_at) \
                 VALUES (?, ?, 'unknown', ?, NULL, ?) \
                 ON CONFLICT(account_id, client_order_id) DO UPDATE SET \
                   state = 'unknown', intent_json = excluded.intent_json, \
                   ack_json = NULL, created_at = excluded.created_at",
            )
            .bind(&store.account_id)
            .bind(&key)
            .bind(&intent_json)
            .bind(created_at)
            .execute(&store.pool)
            .await
            .map_err(|error| {
                BrokerError::Rejected(format!("could not persist unknown order: {error}"))
            })?;
            Ok(())
        })
    }

    fn persist_seen(
        &self,
        key: &str,
        intent: &OrderIntent,
        ack: &PlaceAck,
    ) -> Result<(), BrokerError> {
        let Some(store) = self.unknown_store.clone() else {
            return Ok(());
        };
        let intent_json = serde_json::to_string(intent)
            .map_err(|error| BrokerError::Rejected(format!("could not encode order: {error}")))?;
        let ack_json = serde_json::to_string(ack)
            .map_err(|error| BrokerError::Rejected(format!("could not encode ack: {error}")))?;
        let key = key.to_owned();
        self.run(async move {
            sqlx::query(
                "INSERT INTO broker_unknown_orders \
                   (account_id, client_order_id, state, intent_json, ack_json, created_at) \
                 VALUES (?, ?, 'seen', ?, ?, ?) \
                 ON CONFLICT(account_id, client_order_id) DO UPDATE SET \
                   state = 'seen', intent_json = excluded.intent_json, \
                   ack_json = excluded.ack_json",
            )
            .bind(&store.account_id)
            .bind(&key)
            .bind(&intent_json)
            .bind(&ack_json)
            .bind(now_seconds())
            .execute(&store.pool)
            .await
            .map_err(|error| {
                BrokerError::Rejected(format!("could not persist known order: {error}"))
            })?;
            Ok(())
        })
    }

    fn delete_stored(&self, key: &str) -> Result<(), BrokerError> {
        let Some(store) = self.unknown_store.clone() else {
            return Ok(());
        };
        let key = key.to_owned();
        self.run(async move {
            sqlx::query(
                "DELETE FROM broker_unknown_orders \
                 WHERE account_id = ? AND client_order_id = ?",
            )
            .bind(&store.account_id)
            .bind(&key)
            .execute(&store.pool)
            .await
            .map_err(|error| {
                BrokerError::Rejected(format!("could not delete stored order: {error}"))
            })?;
            Ok(())
        })
    }

    fn noted(&mut self, key: &str, error: BrokerError) -> BrokerError {
        if let BrokerError::Rejected(reason) = &error {
            self.events.push(BrokerEvent::Rejected {
                idempotency_key: key.to_owned(),
                reason: reason.clone(),
                ts: now_seconds(),
            });
        }
        error
    }

    fn begin_op(&mut self, key: &str) -> Result<(), BrokerError> {
        if self.unknown_ops.contains(key) {
            return Err(BrokerError::UnknownOutcome(
                "an earlier attempt of this operation was not answered".to_owned(),
            ));
        }
        self.unknown_ops.insert(key.to_owned());
        Ok(())
    }

    fn finish_op(&mut self, key: &str, error: Option<&BrokerError>) {
        if !matches!(error, Some(BrokerError::UnknownOutcome(_))) {
            self.unknown_ops.remove(key);
        }
    }

    fn add_unknown_order(&mut self, key: &str, intent: &OrderIntent) {
        if !self
            .orders
            .iter()
            .any(|row| row.idempotency_key == key && row.status == OrderStatus::Unknown)
        {
            self.orders.push(unknown_order(key, intent, now_seconds()));
        }
    }

    fn validate_intent(&self, intent: &OrderIntent) -> Result<(), BrokerError> {
        if intent.symbol.trim().is_empty() {
            return Err(BrokerError::Rejected("the order needs a symbol".to_owned()));
        }
        if !intent.lots.is_finite() || intent.lots <= 0.0 {
            return Err(BrokerError::Rejected("`lots` must be positive".to_owned()));
        }
        if self.specs.get(&intent.symbol).is_none() {
            return Err(BrokerError::Rejected(format!(
                "the gateway does not list {}",
                intent.symbol
            )));
        }
        self.specs.lots(&intent.symbol, intent.lots)?;
        if let Some(price) = intent.price {
            self.specs.price(&intent.symbol, price)?;
        }
        if let Some(stop) = intent.stop {
            self.specs.price(&intent.symbol, stop)?;
        }
        if let Some(take) = intent.take {
            self.specs.price(&intent.symbol, take)?;
        }
        Ok(())
    }

    fn deal_of(&self, raw: &GatewayDeal) -> Result<Deal, BrokerError> {
        let kind = fill_kind(&raw.kind)?;
        Ok(Deal {
            position_id: raw.position_id.clone(),
            symbol: raw.symbol.clone(),
            ts: raw.ts,
            kind,
            side: raw.side,
            price: raw.price,
            lots: raw.lots,
            gross: raw.gross,
            commission: raw.commission.unwrap_or(0.0),
            swap: raw.swap.unwrap_or(0.0),
            swap_fallback: false,
            costs_unknown: raw.commission.is_none() || raw.swap.is_none(),
        })
    }

    /// Remember an execution emitted by an immediate answer or live event, so
    /// the same execution arriving later as a deal is not queued again.
    fn remember_execution(&mut self, event: &BrokerEvent) {
        let entry = match event {
            BrokerEvent::Filled {
                order_id,
                position_id,
                price,
                lots,
                ..
            } => EmittedExecution {
                position_id: position_id.clone(),
                order_id: Some(order_id.clone()),
                close: false,
                lots: *lots,
                price: *price,
            },
            BrokerEvent::Closed {
                position_id,
                price,
                lots,
                ..
            } => EmittedExecution {
                position_id: Some(position_id.clone()),
                order_id: None,
                close: true,
                lots: *lots,
                price: *price,
            },
            _ => return,
        };
        // ponytail: a small in-memory window; executions whose deals never
        // arrive are evicted once it grows past 4096.
        if self.emitted_executions.len() >= 4096 {
            self.emitted_executions.remove(0);
        }
        self.emitted_executions.push(entry);
    }

    fn take_matching_execution(&mut self, deal: &GatewayDeal, close: bool) -> bool {
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0);
        let deal_order = deal.order_id.as_deref().or(deal.client_id.as_deref());
        let index = self.emitted_executions.iter().position(|entry| {
            let same_execution = entry.close == close
                && same(entry.lots, deal.lots)
                && same(entry.price, deal.price);
            let same_position = entry.position_id.as_deref() == Some(deal.position_id.as_str());
            let same_order = !close
                && entry.position_id.is_none()
                && deal_order.is_some()
                && entry.order_id.as_deref() == deal_order;
            same_execution && (same_position || same_order)
        });
        match index {
            Some(index) => {
                self.emitted_executions.remove(index);
                true
            }
            None => false,
        }
    }

    /// Queue one event per deal not delivered before, oldest first. The
    /// caller advances the cursor only after this returns.
    fn queue_deal_events(&mut self, deals: &[GatewayDeal]) {
        let mut ordered: Vec<&GatewayDeal> = deals.iter().collect();
        ordered.sort_by_key(|deal| deal.ts);
        for deal in ordered {
            if self.delivered_deals.contains_key(&deal.id) {
                continue;
            }
            let Ok(kind) = fill_kind(&deal.kind) else {
                continue;
            };
            let close = matches!(kind, FillKind::Partial | FillKind::Exit);
            let event = match kind {
                FillKind::Entry | FillKind::Add => BrokerEvent::Filled {
                    order_id: deal
                        .order_id
                        .clone()
                        .or_else(|| deal.client_id.clone())
                        .unwrap_or_else(|| deal.id.clone()),
                    position_id: Some(deal.position_id.clone()),
                    symbol: deal.symbol.clone(),
                    side: deal.side,
                    price: deal.price,
                    lots: deal.lots,
                    commission: deal.commission.unwrap_or(0.0),
                    swap: deal.swap.unwrap_or(0.0),
                    costs_unknown: deal.commission.is_none() || deal.swap.is_none(),
                    entry_time_unknown: false,
                    ts: deal.ts,
                },
                FillKind::Partial | FillKind::Exit => BrokerEvent::Closed {
                    position_id: deal.position_id.clone(),
                    price: deal.price,
                    lots: deal.lots,
                    reason: if kind == FillKind::Partial {
                        CloseReason::Partial
                    } else {
                        CloseReason::Full
                    },
                    gross: deal.gross,
                    commission: deal.commission.unwrap_or(0.0),
                    swap: deal.swap.unwrap_or(0.0),
                    costs_unknown: deal.commission.is_none() || deal.swap.is_none(),
                    ts: deal.ts,
                },
            };
            self.delivered_deals.insert(deal.id.clone(), deal.ts);
            if !self.take_matching_execution(deal, close) {
                self.events.push(event);
            }
        }
    }

    fn advance_deals_cursor(&mut self, deals: &[GatewayDeal]) {
        if let Some(latest) = deals.iter().map(|deal| deal.ts).max() {
            self.deals_since = self.deals_since.max(latest);
            // Only deals at/after the inclusive cursor can be returned again.
            self.delivered_deals.retain(|_, ts| *ts >= self.deals_since);
        }
    }

    fn replace_snapshot(&mut self, fresh: SnapshotResult, keep: impl Fn(&Order) -> bool) {
        let pending: Vec<Order> = self
            .orders
            .iter()
            .filter(|row| keep(row))
            .cloned()
            .collect();
        self.positions = fresh.positions;
        self.orders = fresh.orders;
        for row in pending {
            if !self.orders.iter().any(|existing| {
                existing.idempotency_key == row.idempotency_key
                    && existing.status == OrderStatus::Unknown
            }) {
                self.orders.push(row);
            }
        }
        self.balance = Some(fresh.balance);
    }

    fn convert_event(&mut self, value: Value, out: &mut Vec<BrokerEvent>) {
        let Ok(event) = serde_json::from_value::<GatewayEvent>(value) else {
            return;
        };
        match event {
            GatewayEvent::Fill {
                order_id,
                position_id,
                symbol,
                side,
                price,
                lots,
                commission,
                swap,
                ts,
            } => {
                if self.specs.price(&symbol, price).is_err()
                    || self.specs.lots(&symbol, lots).is_err()
                {
                    return;
                }
                let event = BrokerEvent::Filled {
                    order_id,
                    position_id,
                    symbol,
                    side,
                    price,
                    lots,
                    commission: commission.unwrap_or(0.0),
                    swap: swap.unwrap_or(0.0),
                    costs_unknown: commission.is_none() || swap.is_none(),
                    entry_time_unknown: false,
                    ts,
                };
                self.remember_execution(&event);
                out.push(event);
            }
            GatewayEvent::Close {
                position_id,
                price,
                lots,
                reason,
                gross,
                commission,
                swap,
                ts,
            } => {
                if !price.is_finite() || price <= 0.0 || !lots.is_finite() || lots <= 0.0 {
                    return;
                }
                let symbol = self
                    .positions
                    .iter()
                    .find(|row| row.id == position_id)
                    .map(|row| row.symbol.clone());
                if let Some(symbol) = symbol {
                    if self.specs.price(&symbol, price).is_err()
                        || self.specs.lots(&symbol, lots).is_err()
                    {
                        return;
                    }
                }
                let reason = match reason.as_deref() {
                    Some("partial") => CloseReason::Partial,
                    Some("full") => CloseReason::Full,
                    _ => return,
                };
                let event = BrokerEvent::Closed {
                    position_id,
                    price,
                    lots,
                    reason,
                    gross,
                    commission: commission.unwrap_or(0.0),
                    swap: swap.unwrap_or(0.0),
                    costs_unknown: commission.is_none() || swap.is_none(),
                    ts,
                };
                self.remember_execution(&event);
                out.push(event);
            }
            GatewayEvent::Reject {
                idempotency_key,
                reason,
                ts,
            } => out.push(BrokerEvent::Rejected {
                idempotency_key: idempotency_key.unwrap_or_default(),
                reason,
                ts,
            }),
            GatewayEvent::OrderChanged {
                order_id,
                idempotency_key,
                symbol,
                side,
                kind,
                lots,
                price,
                stop,
                take,
                status,
                ts: _,
            } => {
                if let Some(symbol) = &symbol {
                    if self.specs.get(symbol).is_none() {
                        return;
                    }
                }
                let check_symbol = symbol.clone().or_else(|| {
                    self.orders
                        .iter()
                        .find(|order| {
                            order_id.as_deref() == Some(order.id.as_str())
                                || idempotency_key
                                    .as_deref()
                                    .is_some_and(|key| order.idempotency_key == key)
                        })
                        .map(|order| order.symbol.clone())
                });
                if let Some(symbol) = &check_symbol {
                    if self.specs.get(symbol).is_none() {
                        return;
                    }
                    if lots.is_some_and(|value| self.specs.lots(symbol, value).is_err()) {
                        return;
                    }
                    for value in [price, stop, take].into_iter().flatten() {
                        if self.specs.price(symbol, value).is_err() {
                            return;
                        }
                    }
                } else if lots.is_some_and(|value| !value.is_finite() || value <= 0.0)
                    || [price, stop, take]
                        .into_iter()
                        .flatten()
                        .any(|value| !value.is_finite() || value <= 0.0)
                {
                    return;
                }
                if let Some(order) = self.orders.iter_mut().find(|order| {
                    order_id.as_deref() == Some(order.id.as_str())
                        || idempotency_key
                            .as_deref()
                            .is_some_and(|key| order.idempotency_key == key)
                }) {
                    if let Some(symbol) = symbol {
                        order.symbol = symbol;
                    }
                    if let Some(side) = side {
                        order.side = side;
                    }
                    if let Some(kind) = kind {
                        order.kind = kind;
                    }
                    if let Some(lots) = lots {
                        order.lots = lots;
                    }
                    if let Some(price) = price {
                        order.price = Some(price);
                    }
                    if let Some(stop) = stop {
                        order.stop = Some(stop);
                    }
                    if let Some(take) = take {
                        order.take = Some(take);
                    }
                    if let Some(status) = status {
                        order.status = status;
                    }
                }
            }
            GatewayEvent::PositionChanged { position, ts: _ } => {
                if self.specs.check_position(&position).is_err() {
                    return;
                }
                if let Some(index) = self.positions.iter().position(|row| row.id == position.id) {
                    self.positions[index] = position;
                } else if position.lots > 0.0 {
                    self.positions.push(position);
                }
            }
            GatewayEvent::Disconnected { reason, ts } => {
                self.shared.connected.store(false, Ordering::SeqCst);
                out.push(BrokerEvent::Disconnected {
                    reason: reason.unwrap_or_else(|| "the gateway disconnected".to_owned()),
                    ts,
                });
            }
            GatewayEvent::Reconnected { .. } => {
                // Trading stays off until `sync` has fetched a fresh snapshot
                // and deals since the last known time (design §5).
            }
            GatewayEvent::Heartbeat { .. } => {}
        }
    }

    pub(crate) fn venue_account_id(&self) -> String {
        self.account.id.clone()
    }

    pub(crate) fn symbol_specs(&self) -> HashMap<String, SymbolSpec> {
        self.specs
            .symbols()
            .map(|row| {
                let symbol = row.symbol.trim().to_ascii_uppercase();
                let class = oc_core::costs::class_of(&symbol);
                let category = if class == "index" || class == "crypto" {
                    class
                } else {
                    "FOREX"
                };
                let swap = oc_core::journal::SwapProfile::for_symbol(category, None, Some(class));
                (
                    symbol,
                    SymbolSpec {
                        tick_size: row.tick_size,
                        tick_value: row.tick_value,
                        contract_size: row.contract_size,
                        swap: Some(swap),
                    },
                )
            })
            .collect()
    }

    /// 72.2 test seam: report a dropped stream without changing the book or
    /// the live connection.
    pub fn simulate_disconnect(&mut self, reason: &str) {
        self.events.push(BrokerEvent::Disconnected {
            reason: reason.to_owned(),
            ts: now_seconds(),
        });
    }
}

fn capabilities_of(mode: AccountingMode, account: &HelloAccount, read_only: bool) -> Capabilities {
    let caps = &account.capabilities;
    Capabilities {
        mode,
        partial_close: caps.partial_close,
        modify_sl_tp: caps.modify_sl_tp,
        delivery: if caps.delivery.eq_ignore_ascii_case("stream") {
            Delivery::Stream
        } else {
            Delivery::Poll
        },
        history_depth_days: caps.history_depth_days,
        rate_limits: RateLimits {
            per_second: caps.rate_limits.per_second,
            per_minute: caps.rate_limits.per_minute,
        },
        account_metrics: caps.account_metrics,
        read_only,
    }
}

fn unknown_order(key: &str, intent: &OrderIntent, created_at: i64) -> Order {
    Order {
        id: format!("unknown:{key}"),
        symbol: intent.symbol.clone(),
        side: intent.side,
        kind: intent.kind,
        lots: intent.lots,
        price: intent.price,
        stop: intent.stop,
        take: intent.take,
        status: OrderStatus::Unknown,
        created_at,
        filled_at: None,
        idempotency_key: key.to_owned(),
    }
}

impl BrokerAdapter for GatewayBroker {
    fn test_connection(&mut self) -> Result<(), String> {
        if !self.shared.connected.load(Ordering::SeqCst) || self.reader.is_finished() {
            return Err("the gateway is disconnected".to_owned());
        }
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn accounts(&self) -> Vec<Account> {
        self.accounts.clone()
    }

    fn balance(&self, account: &str) -> Option<Balance> {
        if account == self.account.id {
            self.balance.clone()
        } else {
            None
        }
    }

    fn positions(&self, account: &str) -> Vec<Position> {
        if account == self.account.id {
            self.positions.clone()
        } else {
            Vec::new()
        }
    }

    fn orders(&self, account: &str) -> Vec<Order> {
        if account == self.account.id {
            self.orders.clone()
        } else {
            Vec::new()
        }
    }

    fn place(
        &mut self,
        account: &str,
        intent: &OrderIntent,
        idempotency_key: &str,
    ) -> Result<PlaceAck, BrokerError> {
        self.writable()?;
        self.own(account)?;
        let key = idempotency_key.trim();
        if key.is_empty() {
            return Err(self.noted(
                key,
                BrokerError::Rejected("an order needs an idempotency key".to_owned()),
            ));
        }
        if let Some(seen) = self.seen.get(key) {
            if seen.intent != *intent {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Ok(seen.ack.clone());
        }
        if let Some(pending) = self.unknown.get(key) {
            if *pending != *intent {
                return Err(BrokerError::IdempotencyReuseMismatch);
            }
            return Err(BrokerError::UnknownOutcome(
                "an earlier attempt with this key was not answered".to_owned(),
            ));
        }
        if let Err(error) = self.validate_intent(intent) {
            return Err(self.noted(key, error));
        }
        if !self.shared.connected.load(Ordering::SeqCst) {
            return Err(self.noted(
                key,
                BrokerError::Rejected("the gateway is disconnected".to_owned()),
            ));
        }
        self.unknown.insert(key.to_owned(), intent.clone());
        if let Err(error) = self.persist_unknown(key, intent) {
            self.unknown.remove(key);
            return Err(self.noted(key, error));
        }
        let params = match serde_json::to_value(PlaceParams {
            account: account.to_owned(),
            client_id: key.to_owned(),
            intent: intent.clone(),
        }) {
            Ok(params) => params,
            Err(_) => {
                self.unknown.remove(key);
                let _ = self.delete_stored(key);
                return Err(self.noted(
                    key,
                    BrokerError::Rejected("the order could not be encoded".to_owned()),
                ));
            }
        };
        let answer = self.request("place", params);
        let value = match answer {
            Ok(value) => value,
            Err(error @ BrokerError::UnknownOutcome(_)) => {
                self.add_unknown_order(key, intent);
                return Err(error);
            }
            Err(error) => {
                self.unknown.remove(key);
                if let Err(error) = self.delete_stored(key) {
                    tracing::warn!(?error, key, "could not clear refused order");
                }
                return Err(self.noted(key, error));
            }
        };
        let result: PlaceResult = match parse(value, "place") {
            Ok(result) => result,
            Err(_) => {
                self.add_unknown_order(key, intent);
                return Err(BrokerError::UnknownOutcome(
                    "the gateway sent a malformed place answer".to_owned(),
                ));
            }
        };
        match result.outcome.as_str() {
            "accepted" => {}
            "rejected" => {
                let reason = result
                    .reason
                    .unwrap_or_else(|| "the gateway rejected the order".to_owned());
                self.unknown.remove(key);
                if let Err(error) = self.delete_stored(key) {
                    tracing::warn!(?error, key, "could not clear refused order");
                }
                self.events.push(BrokerEvent::Rejected {
                    idempotency_key: key.to_owned(),
                    reason: reason.clone(),
                    ts: result.ts.unwrap_or_else(now_seconds),
                });
                return Err(BrokerError::Rejected(reason));
            }
            "unknown" => {
                self.add_unknown_order(key, intent);
                return Err(BrokerError::UnknownOutcome(
                    result
                        .reason
                        .unwrap_or_else(|| "the gateway answered unknown".to_owned()),
                ));
            }
            other => {
                self.add_unknown_order(key, intent);
                return Err(BrokerError::UnknownOutcome(format!(
                    "the gateway sent an unknown order outcome {other:?}"
                )));
            }
        }
        if let Err(error) = self.specs.check_place(&result, intent) {
            self.add_unknown_order(key, intent);
            return Err(BrokerError::UnknownOutcome(format!(
                "the gateway accepted the order with an invalid answer: {error}"
            )));
        }
        let status = result.status.unwrap_or_else(|| {
            if result.filled_price.is_some() || result.position.is_some() {
                OrderStatus::Filled
            } else {
                OrderStatus::Working
            }
        });
        let order_id = result
            .order_id
            .clone()
            .or_else(|| result.order.as_ref().map(|order| order.id.clone()))
            .or_else(|| result.position.as_ref().map(|position| position.id.clone()))
            .unwrap_or_else(|| key.to_owned());
        let ts = result
            .ts
            .or_else(|| result.order.as_ref().and_then(|order| order.filled_at))
            .unwrap_or_else(now_seconds);
        let filled_price = result
            .filled_price
            .or_else(|| result.position.as_ref().map(|position| position.entry));
        if status == OrderStatus::Filled && filled_price.is_none() {
            self.add_unknown_order(key, intent);
            return Err(BrokerError::UnknownOutcome(
                "the gateway filled the order without a price".to_owned(),
            ));
        }
        if status == OrderStatus::Filled && result.filled_lots.is_none() {
            self.add_unknown_order(key, intent);
            return Err(BrokerError::UnknownOutcome(
                "the gateway filled the order without filled_lots".to_owned(),
            ));
        }
        let filled_lots = result.filled_lots;
        let report_lots = filled_lots.unwrap_or(intent.lots);
        let position_id = result
            .position_id
            .clone()
            .or_else(|| result.position.as_ref().map(|position| position.id.clone()));
        if let Some(mut position) = result.position.clone() {
            if status == OrderStatus::Filled {
                if let Some(lots) = filled_lots {
                    if !self.positions.iter().any(|row| row.id == position.id) {
                        position.lots = lots;
                    }
                }
            }
            if position.lots > 1e-12 {
                if let Some(index) = self.positions.iter().position(|row| row.id == position.id) {
                    self.positions[index] = position;
                } else {
                    self.positions.push(position);
                }
            } else {
                self.positions.retain(|row| row.id != position.id);
            }
        } else if status == OrderStatus::Filled {
            if let (Some(position_id), Some(price)) = (position_id.clone(), filled_price) {
                self.positions.push(Position {
                    id: position_id,
                    symbol: intent.symbol.clone(),
                    side: intent.side,
                    lots: report_lots,
                    entry: price,
                    stop: intent.stop,
                    take: intent.take,
                    opened_at: ts.max(1),
                });
            }
        }
        let order = result.order.clone().unwrap_or_else(|| Order {
            id: order_id.clone(),
            symbol: intent.symbol.clone(),
            side: intent.side,
            kind: intent.kind,
            lots: intent.lots,
            price: intent.price,
            stop: intent.stop,
            take: intent.take,
            status,
            created_at: ts,
            filled_at: (status == OrderStatus::Filled).then_some(ts),
            idempotency_key: key.to_owned(),
        });
        if let Some(index) = self.orders.iter().position(|row| row.id == order.id) {
            self.orders[index] = order;
        } else {
            self.orders.push(order);
        }
        if status == OrderStatus::Filled {
            let event = BrokerEvent::Filled {
                order_id: order_id.clone(),
                position_id: position_id.clone(),
                symbol: intent.symbol.clone(),
                side: intent.side,
                price: filled_price.unwrap_or_default(),
                lots: report_lots,
                commission: result.commission.unwrap_or(0.0),
                swap: result.swap.unwrap_or(0.0),
                costs_unknown: result.commission.is_none() || result.swap.is_none(),
                entry_time_unknown: false,
                ts,
            };
            self.remember_execution(&event);
            self.events.push(event);
        }
        let ack = PlaceAck {
            order_id,
            status,
            filled_price: (status == OrderStatus::Filled).then(|| filled_price.unwrap_or_default()),
            filled_lots,
            position_id,
            warning: None,
            warning_reason: None,
        };
        self.unknown.remove(key);
        self.seen.insert(
            key.to_owned(),
            Seen {
                ack: ack.clone(),
                intent: intent.clone(),
            },
        );
        if let Err(error) = self.persist_seen(key, intent, &ack) {
            tracing::warn!(?error, key, "could not persist known order");
        }
        Ok(ack)
    }

    fn modify(&mut self, account: &str, id: &str, patch: &OrderPatch) -> Result<(), BrokerError> {
        self.writable()?;
        self.own(account)?;
        if !self.shared.connected.load(Ordering::SeqCst) {
            return Err(BrokerError::Rejected(
                "the gateway is disconnected".to_owned(),
            ));
        }
        let params = serde_json::to_value(ModifyParams {
            account: account.to_owned(),
            order_id: id.to_owned(),
            patch: patch.clone(),
        })
        .map_err(|_| BrokerError::Rejected("the amend could not be encoded".to_owned()))?;
        let op = format!("modify:{id}");
        self.begin_op(&op)?;
        let answer = match self.request("modify", params) {
            Ok(value) => value,
            Err(error) => {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
        };
        match answer.get("outcome").and_then(Value::as_str) {
            Some("accepted") => {}
            Some("rejected") => {
                let reason = answer
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("the gateway rejected the amend")
                    .to_owned();
                let error = BrokerError::Rejected(reason);
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
            Some("unknown") => {
                let reason = answer
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("the gateway answered unknown to the amend")
                    .to_owned();
                let error = BrokerError::UnknownOutcome(reason);
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
            Some(other) => {
                let error = BrokerError::UnknownOutcome(format!(
                    "the gateway sent an unknown modify outcome {other:?}"
                ));
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
            None => {
                let error = BrokerError::UnknownOutcome(
                    "the gateway sent a modify answer without an outcome".to_owned(),
                );
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
        }
        self.finish_op(&op, None);
        if let Some(row) = self.orders.iter_mut().find(|row| row.id == id) {
            if let Some(price) = patch.price {
                row.price = Some(price);
            }
            if patch.clear_stop {
                row.stop = None;
            } else if let Some(stop) = patch.stop {
                row.stop = Some(stop);
            }
            if patch.clear_take {
                row.take = None;
            } else if let Some(take) = patch.take {
                row.take = Some(take);
            }
            if let Some(lots) = patch.lots {
                row.lots = lots;
            }
        }
        if let Some(row) = self.positions.iter_mut().find(|row| row.id == id) {
            if patch.clear_stop {
                row.stop = None;
            } else if let Some(stop) = patch.stop {
                row.stop = Some(stop);
            }
            if patch.clear_take {
                row.take = None;
            } else if let Some(take) = patch.take {
                row.take = Some(take);
            }
        }
        Ok(())
    }

    fn cancel(&mut self, account: &str, id: &str) -> Result<(), BrokerError> {
        self.writable()?;
        self.own(account)?;
        let row = self
            .orders
            .iter()
            .find(|row| row.id == id)
            .cloned()
            .ok_or(BrokerError::UnknownOrder)?;
        if row.status != OrderStatus::Working {
            return Err(BrokerError::Rejected(format!("order {id} is not working")));
        }
        if !self.shared.connected.load(Ordering::SeqCst) {
            return Err(BrokerError::Rejected(
                "the gateway is disconnected".to_owned(),
            ));
        }
        let params = serde_json::to_value(CancelParams {
            account: account.to_owned(),
            order_id: id.to_owned(),
        })
        .map_err(|_| BrokerError::Rejected("the cancel could not be encoded".to_owned()))?;
        let op = format!("cancel:{id}");
        self.begin_op(&op)?;
        let answer = match self.request("cancel", params) {
            Ok(value) => value,
            Err(error) => {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
        };
        match answer.get("outcome").and_then(Value::as_str) {
            Some("accepted") => {}
            Some("rejected") => {
                let reason = answer
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("the gateway rejected the cancel")
                    .to_owned();
                let error = BrokerError::Rejected(reason);
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
            Some("unknown") => {
                let reason = answer
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("the gateway answered unknown to the cancel")
                    .to_owned();
                let error = BrokerError::UnknownOutcome(reason);
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
            Some(other) => {
                let error = BrokerError::UnknownOutcome(format!(
                    "the gateway sent an unknown cancel outcome {other:?}"
                ));
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
            None => {
                let error = BrokerError::UnknownOutcome(
                    "the gateway sent a cancel answer without an outcome".to_owned(),
                );
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
        }
        self.finish_op(&op, None);
        let ts = answer
            .get("ts")
            .and_then(Value::as_i64)
            .unwrap_or_else(now_seconds);
        if let Some(row) = self.orders.iter_mut().find(|row| row.id == id) {
            row.status = OrderStatus::Cancelled;
        }
        self.events.push(BrokerEvent::Cancelled {
            order_id: id.to_owned(),
            ts,
        });
        Ok(())
    }

    fn close(&mut self, account: &str, part: &PartClose) -> Result<(), BrokerError> {
        self.writable()?;
        self.own(account)?;
        let open = self
            .positions
            .iter()
            .find(|row| row.id == part.position_id)
            .cloned()
            .ok_or(BrokerError::UnknownOrder)?;
        if !part.lots.is_finite() || part.lots <= 0.0 {
            return Err(BrokerError::Rejected("`lots` must be positive".to_owned()));
        }
        if part.lots > open.lots + 1e-9 {
            return Err(BrokerError::TooLarge);
        }
        let partial = (open.lots - part.lots).abs() > 1e-9;
        if partial && !self.capabilities.partial_close {
            return Err(BrokerError::Rejected(
                "this gateway cannot partially close".to_owned(),
            ));
        }
        if !self.shared.connected.load(Ordering::SeqCst) {
            return Err(BrokerError::Rejected(
                "the gateway is disconnected".to_owned(),
            ));
        }
        let params = serde_json::to_value(CloseParams {
            account: account.to_owned(),
            position_id: part.position_id.clone(),
            lots: part.lots,
        })
        .map_err(|_| BrokerError::Rejected("the close could not be encoded".to_owned()))?;
        let op = format!("close:{}", part.position_id);
        self.begin_op(&op)?;
        let answer = match self.request("close", params) {
            Ok(value) => value,
            Err(error) => {
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
        };
        let result: CloseResult = match parse(answer, "close") {
            Ok(result) => result,
            Err(_) => {
                let error = BrokerError::UnknownOutcome(
                    "the gateway sent a malformed close answer".to_owned(),
                );
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
        };
        match result.outcome.as_str() {
            "accepted" => {}
            "rejected" => {
                let reason = result
                    .reason
                    .unwrap_or_else(|| "the gateway rejected the close".to_owned());
                let error = BrokerError::Rejected(reason);
                self.finish_op(&op, Some(&error));
                return Err(self.noted(&op, error));
            }
            "unknown" => {
                let error = BrokerError::UnknownOutcome(
                    result
                        .reason
                        .unwrap_or_else(|| "the gateway answered unknown to the close".to_owned()),
                );
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
            other => {
                let error = BrokerError::UnknownOutcome(format!(
                    "the gateway sent an unknown close outcome {other:?}"
                ));
                self.finish_op(&op, Some(&error));
                return Err(error);
            }
        }
        if let Err(error) = self.specs.check_close(&open.symbol, &result, part.lots) {
            let error = BrokerError::UnknownOutcome(format!(
                "the gateway accepted the close with an invalid answer: {error}"
            ));
            self.finish_op(&op, Some(&error));
            return Err(error);
        }
        self.finish_op(&op, None);
        let lots = result.lots.unwrap_or(part.lots);
        let fully = (open.lots - lots).abs() < 1e-9;
        if fully {
            self.positions.retain(|row| row.id != part.position_id);
        } else if let Some(row) = self
            .positions
            .iter_mut()
            .find(|row| row.id == part.position_id)
        {
            row.lots = (row.lots - lots).max(0.0);
        }
        let event = BrokerEvent::Closed {
            position_id: part.position_id.clone(),
            price: result.price.unwrap_or_default(),
            lots,
            reason: if fully {
                CloseReason::Full
            } else {
                CloseReason::Partial
            },
            gross: None,
            commission: result.commission.unwrap_or(0.0),
            swap: result.swap.unwrap_or(0.0),
            costs_unknown: result.commission.is_none() || result.swap.is_none(),
            ts: result.ts.unwrap_or_else(now_seconds),
        };
        self.remember_execution(&event);
        self.events.push(event);
        Ok(())
    }

    fn events(&mut self) -> Vec<BrokerEvent> {
        let mut events = std::mem::take(&mut self.events);
        let incoming = {
            let mut queue = self.shared.incoming.lock().expect("incoming lock");
            std::mem::take(&mut *queue)
        };
        for value in incoming {
            self.convert_event(value, &mut events);
        }
        events
    }

    fn deals(&self, account: &str, since: i64) -> Vec<Deal> {
        if self.own(account).is_err() || !self.shared.connected.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let params = match serde_json::to_value(DealsParams {
            account: account.to_owned(),
            since,
        }) {
            Ok(params) => params,
            Err(_) => return Vec::new(),
        };
        let Ok(value) = self.request("deals", params) else {
            return Vec::new();
        };
        let Ok(result) = parse::<DealsResult>(value, "deals") else {
            return Vec::new();
        };
        let mut deals = Vec::new();
        for row in &result.deals {
            if self.specs.check_deal(row).is_err() {
                continue;
            }
            if let Ok(deal) = self.deal_of(row) {
                deals.push(deal);
            }
        }
        deals
    }

    fn sync(&mut self, account: &str) -> Result<(), BrokerError> {
        self.own(account)?;
        if self.reader.is_finished() {
            self.reconnect()?;
        }
        let params = serde_json::to_value(SnapshotParams {
            account: account.to_owned(),
        })
        .map_err(|_| {
            BrokerError::Rejected("the snapshot request could not be encoded".to_owned())
        })?;
        let value = self.request("snapshot", params)?;
        let snapshot: SnapshotResult = parse(value, "snapshot")?;
        self.specs.check_snapshot(&snapshot)?;
        let deals_params = serde_json::to_value(DealsParams {
            account: account.to_owned(),
            since: self.deals_since,
        })
        .map_err(|_| BrokerError::Rejected("the deals request could not be encoded".to_owned()))?;
        let deals_value = self.request("deals", deals_params)?;
        let deals: DealsResult = parse(deals_value, "deals")?;
        for row in &deals.deals {
            self.specs.check_deal(row)?;
        }
        self.queue_deal_events(&deals.deals);
        self.advance_deals_cursor(&deals.deals);
        self.replace_snapshot(snapshot, |row| row.status == OrderStatus::Unknown);
        self.shared.connected.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn resolve_unknown(
        &mut self,
        account: &str,
        client_order_id: &str,
        resolution: UnknownResolution,
    ) -> Result<(), BrokerError> {
        self.own(account)?;
        let key = client_order_id.trim().to_owned();
        let intent = self.unknown.get(&key).cloned().ok_or_else(|| {
            BrokerError::Rejected(format!("no unknown order with client id {key}"))
        })?;
        let snapshot_value = self.request(
            "snapshot",
            serde_json::to_value(SnapshotParams {
                account: account.to_owned(),
            })
            .map_err(|_| {
                BrokerError::Rejected("the snapshot request could not be encoded".to_owned())
            })?,
        )?;
        let fresh: SnapshotResult = parse(snapshot_value, "snapshot")?;
        self.specs.check_snapshot(&fresh)?;
        let deals_value = self.request(
            "deals",
            serde_json::to_value(DealsParams {
                account: account.to_owned(),
                since: self.deals_since,
            })
            .map_err(|_| {
                BrokerError::Rejected("the deals request could not be encoded".to_owned())
            })?,
        )?;
        let deals: DealsResult = parse(deals_value, "deals")?;
        for row in &deals.deals {
            self.specs.check_deal(row)?;
        }
        let order_match = fresh
            .orders
            .iter()
            .find(|row| row.idempotency_key == key)
            .cloned();
        let order_match_id = order_match.as_ref().map(|row| row.id.clone());
        let key_deals: Vec<GatewayDeal> = deals
            .deals
            .iter()
            .filter(|row| {
                row.client_id.as_deref() == Some(key.as_str())
                    || (row.client_id.is_none()
                        && row.order_id.is_some()
                        && row.order_id == order_match_id)
            })
            .cloned()
            .collect();
        match resolution {
            UnknownResolution::Adopted => {
                if order_match.is_none() && key_deals.is_empty() {
                    return Err(BrokerError::Rejected(format!(
                        "the gateway has no order or deal with client id {key}"
                    )));
                }
                let position_id = key_deals
                    .iter()
                    .find(|row| matches!(row.kind.as_str(), "entry" | "add"))
                    .or_else(|| key_deals.first())
                    .map(|row| row.position_id.clone())
                    .or_else(|| order_match.as_ref().map(|row| row.id.clone()));
                let mut adopted_position = position_id
                    .as_ref()
                    .and_then(|id| fresh.positions.iter().find(|row| &row.id == id).cloned());
                if adopted_position.is_none() {
                    if let Some(order) = &order_match {
                        if order.status == OrderStatus::Filled {
                            adopted_position = fresh
                                .positions
                                .iter()
                                .find(|row| {
                                    row.symbol == order.symbol
                                        && row.side == order.side
                                        && row.lots + 1e-9 >= order.lots
                                })
                                .cloned();
                        }
                    }
                }
                let order_id = order_match
                    .as_ref()
                    .map(|row| row.id.clone())
                    .or_else(|| key_deals.iter().find_map(|row| row.order_id.clone()))
                    .or_else(|| position_id.clone())
                    .unwrap_or_else(|| key.clone());
                let status = match order_match.as_ref().map(|row| row.status) {
                    Some(OrderStatus::Cancelled) => OrderStatus::Cancelled,
                    Some(OrderStatus::Rejected) => OrderStatus::Rejected,
                    Some(OrderStatus::Working)
                        if key_deals.is_empty() && adopted_position.is_none() =>
                    {
                        OrderStatus::Working
                    }
                    _ if !key_deals.is_empty() || adopted_position.is_some() => OrderStatus::Filled,
                    Some(status) => status,
                    None => OrderStatus::Filled,
                };
                let opening: Vec<&GatewayDeal> = key_deals
                    .iter()
                    .filter(|row| matches!(row.kind.as_str(), "entry" | "add"))
                    .collect();
                let mut events = Vec::new();
                if opening.is_empty() && status == OrderStatus::Filled {
                    if let Some(position) = adopted_position.clone() {
                        let (symbol, side, lots) = match &order_match {
                            Some(order) => (order.symbol.clone(), order.side, order.lots),
                            None => (position.symbol.clone(), position.side, position.lots),
                        };
                        events.push(BrokerEvent::Filled {
                            order_id: order_id.clone(),
                            position_id: Some(position.id.clone()),
                            symbol,
                            side,
                            price: position.entry,
                            lots,
                            commission: 0.0,
                            swap: 0.0,
                            costs_unknown: true,
                            entry_time_unknown: false,
                            ts: position.opened_at.max(1),
                        });
                    }
                }
                for event in &events {
                    self.remember_execution(event);
                }
                let filled_price = (status == OrderStatus::Filled).then(|| {
                    adopted_position
                        .as_ref()
                        .map(|row| row.entry)
                        .or_else(|| {
                            opening
                                .first()
                                .copied()
                                .or_else(|| key_deals.first())
                                .map(|deal| deal.price)
                        })
                        .unwrap_or_default()
                });
                self.queue_deal_events(&deals.deals);
                self.advance_deals_cursor(&deals.deals);
                self.events.extend(events);
                self.replace_snapshot(fresh, |row| {
                    row.status == OrderStatus::Unknown && row.idempotency_key != key
                });
                self.unknown.remove(&key);
                let ack = PlaceAck {
                    order_id,
                    status,
                    filled_price,
                    filled_lots: None,
                    position_id: adopted_position.map(|row| row.id),
                    warning: None,
                    warning_reason: None,
                };
                if let Err(error) = self.persist_seen(&key, &intent, &ack) {
                    tracing::warn!(?error, key, "could not persist adopted order");
                }
                self.seen.insert(key, Seen { ack, intent });
                Ok(())
            }
            UnknownResolution::NotDelivered => {
                let known_positions: HashSet<String> =
                    self.positions.iter().map(|row| row.id.clone()).collect();
                let unexplained_position = fresh.positions.iter().any(|row| {
                    !known_positions.contains(&row.id)
                        && row.symbol.eq_ignore_ascii_case(intent.symbol.trim())
                        && row.side == intent.side
                        && row.lots + 1e-9 >= intent.lots
                });
                if order_match.is_some() || !key_deals.is_empty() || unexplained_position {
                    return Err(BrokerError::Rejected(format!(
                        "the gateway may hold client id {key}; adopt it instead"
                    )));
                }
                self.queue_deal_events(&deals.deals);
                self.advance_deals_cursor(&deals.deals);
                self.replace_snapshot(fresh, |row| {
                    row.status == OrderStatus::Unknown && row.idempotency_key != key
                });
                self.unknown.remove(&key);
                if let Err(error) = self.delete_stored(&key) {
                    tracing::warn!(?error, key, "could not clear not-delivered order");
                }
                Ok(())
            }
        }
    }

    fn on_tick(&mut self, _symbol: &str, _bid: f64, _ask: f64) {}
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    use std::time::Instant;

    async fn upgrade(ws: axum::extract::ws::WebSocketUpgrade) -> axum::response::Response {
        ws.on_upgrade(|mut socket| async move { while let Some(Ok(_)) = socket.recv().await {} })
    }

    /// 72.3 reviewer major 7: acquiring the writer lock is inside the request
    /// deadline, so a stalled socket cannot wait forever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stalled_writer_counts_against_the_request_deadline() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let router = axum::Router::new().route("/", axum::routing::any(upgrade));
        tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve");
        });
        let socket = Route::direct()
            .websocket(&format!("ws://{address}"))
            .await
            .expect("socket");
        let (sink, stream) = socket.split();
        let shared = Arc::new(Shared {
            writer: tokio::sync::Mutex::new(sink),
            pending: StdMutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            connected: AtomicBool::new(true),
            incoming: StdMutex::new(Vec::new()),
        });
        let _reader = tokio::spawn(read_loop(stream, shared.clone()));
        let (locked, ready) = tokio::sync::oneshot::channel();
        let holder = {
            let shared = shared.clone();
            tokio::spawn(async move {
                let _guard = shared.writer.lock().await;
                let _ = locked.send(());
                tokio::time::sleep(Duration::from_secs(2)).await;
            })
        };
        ready.await.expect("lock held");
        let started = Instant::now();
        let result = request_async(&shared, "place", json!({}), Duration::from_millis(50)).await;
        let elapsed = started.elapsed();
        holder.abort();
        assert!(
            matches!(result, Err(BrokerError::UnknownOutcome(_))),
            "{result:?}"
        );
        // The holder keeps the lock for two seconds; a 50 ms deadline that
        // waits much longer than a second means the deadline was ignored.
        assert!(
            elapsed < Duration::from_secs(1),
            "waited {elapsed:?} for the writer lock"
        );
    }
}

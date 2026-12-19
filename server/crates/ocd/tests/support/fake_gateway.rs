//! Fake broker gateway for protocol v1 tests (docs/design/BROKER_GATEWAY.md).
//!
//! It speaks the wire JSON directly over axum's WebSocket: hello with accounts
//! and modes, snapshot/symbols/deals, place/modify/cancel/close, pushed events,
//! dropped answers, timeouts and a wrong protocol version. Terminal logins and
//! passwords stay in this process and are never put into a frame.

#![allow(dead_code)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State as AxumState,
    },
    response::Response,
    routing::any,
    Router,
};
use oc_core::broker::AccountingMode;
use serde_json::{json, Map, Value};

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(1)
}

#[derive(Clone)]
enum Control {
    Event(Value),
    Close,
}

#[derive(Clone, Copy)]
enum NextPlace {
    Reply,
    Timeout { deliver: bool },
    Drop { deliver: bool },
}

#[derive(Clone)]
struct FakeAccount {
    id: String,
    label: String,
    currency: String,
    mode: AccountingMode,
    environment: String,
    capabilities: Value,
}

struct State {
    version: Value,
    token: String,
    terminal_login: String,
    terminal_password: String,
    accounts: Vec<FakeAccount>,
    symbols: Vec<Value>,
    balance: Value,
    positions: Vec<Value>,
    orders: Vec<Value>,
    deals: Vec<Value>,
    seen: HashMap<String, (Value, Value)>,
    next_order: i64,
    next_position: i64,
    next_deal: i64,
    traffic: Vec<String>,
    control: tokio::sync::broadcast::Sender<Control>,
    next_place: NextPlace,
    fill_costs: Option<(Option<f64>, Option<f64>)>,
    close_costs: Option<(Option<f64>, Option<f64>)>,
    fill_price_override: Option<f64>,
    non_finite_next_place: bool,
    refuse: Option<String>,
    /// One-shot answer override for a method: `(method, result payload)`.
    result_overrides: Vec<(String, Value)>,
    /// One-shot raw answer override for a method; `{id}` is replaced by the
    /// request id so a malformed answer still names its request.
    raw_overrides: Vec<(String, String)>,
    /// Answer a bad hello token by echoing the token it received.
    echo_token_on_auth: bool,
}

#[derive(Clone)]
pub struct FakeGateway {
    state: Arc<Mutex<State>>,
}

fn opt(map: &mut Map<String, Value>, key: &str, value: Option<f64>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), json!(value));
    }
}

impl FakeGateway {
    pub fn new(mode: AccountingMode) -> Self {
        let (control, _) = tokio::sync::broadcast::channel(64);
        let cap = json!({
            "partial_close": true,
            "modify_sl_tp": true,
            "delivery": "stream",
            "history_depth_days": 3650,
            "rate_limits": { "per_second": 50, "per_minute": 0 },
            "account_metrics": true
        });
        let account = FakeAccount {
            id: "gw-1".to_owned(),
            label: "Gateway Demo".to_owned(),
            currency: "USD".to_owned(),
            mode,
            environment: "demo".to_owned(),
            capabilities: cap,
        };
        let state = State {
            version: json!(1),
            token: "gw-token-SECRET-81f2".to_owned(),
            terminal_login: "terminal-login-SECRET-4b19".to_owned(),
            terminal_password: "terminal-pass-SECRET-a73c".to_owned(),
            accounts: vec![account],
            symbols: vec![json!({
                "symbol": "EURUSD",
                "tick_size": 0.0001,
                "tick_value": 1.0,
                "contract_size": 100000.0,
                "lot_step": 0.01,
                "min_lot": 0.01,
                "max_lot": 100.0,
                "min_stop": 0.0
            })],
            balance: json!({
                "balance": 10000.0,
                "equity": 10000.0,
                "margin_used": 0.0,
                "free_margin": 10000.0,
                "unpriced": []
            }),
            positions: Vec::new(),
            orders: Vec::new(),
            deals: Vec::new(),
            seen: HashMap::new(),
            next_order: 7000,
            next_position: 9000,
            next_deal: 5000,
            traffic: Vec::new(),
            control,
            next_place: NextPlace::Reply,
            fill_costs: None,
            close_costs: None,
            fill_price_override: None,
            non_finite_next_place: false,
            refuse: None,
            result_overrides: Vec::new(),
            raw_overrides: Vec::new(),
            echo_token_on_auth: false,
        };
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    pub fn with_version(mode: AccountingMode, version: u32) -> Self {
        let fake = Self::new(mode);
        fake.state.lock().expect("state").version = json!(version);
        fake
    }

    /// A hello version that is absent, a string, or otherwise not the integer
    /// the protocol expects. `Value::Null` omits the field.
    pub fn with_version_value(mode: AccountingMode, version: Value) -> Self {
        let fake = Self::new(mode);
        fake.state.lock().expect("state").version = version;
        fake
    }

    pub fn set_symbols(&self, symbols: Vec<Value>) {
        self.state.lock().expect("state").symbols = symbols;
    }

    pub fn override_next_result(&self, method: &str, result: Value) {
        self.state
            .lock()
            .expect("state")
            .result_overrides
            .push((method.to_owned(), result));
    }

    pub fn override_next_raw(&self, method: &str, raw: &str) {
        self.state
            .lock()
            .expect("state")
            .raw_overrides
            .push((method.to_owned(), raw.to_owned()));
    }

    pub fn echo_token_on_auth(&self) {
        self.state.lock().expect("state").echo_token_on_auth = true;
    }

    pub fn without_partial_close(mode: AccountingMode) -> Self {
        let fake = Self::new(mode);
        fake.state.lock().expect("state").accounts[0].capabilities["partial_close"] = json!(false);
        fake
    }

    pub fn with_environment(mode: AccountingMode, environment: &str) -> Self {
        let fake = Self::new(mode);
        fake.state.lock().expect("state").accounts[0].environment = environment.to_owned();
        fake
    }

    pub fn with_empty_capabilities(mode: AccountingMode) -> Self {
        let fake = Self::new(mode);
        fake.state.lock().expect("state").accounts[0].capabilities = json!({});
        fake
    }

    /// Two gateway accounts with different accounting modes in one hello.
    pub fn with_two_modes() -> Self {
        let fake = Self::new(AccountingMode::Hedging);
        let mut state = fake.state.lock().expect("state");
        let mut netting = state.accounts[0].clone();
        netting.id = "gw-2".to_owned();
        netting.label = "Gateway Netting".to_owned();
        netting.mode = AccountingMode::Netting;
        state.accounts.push(netting);
        drop(state);
        fake
    }

    pub fn token(&self) -> String {
        self.state.lock().expect("state").token.clone()
    }

    pub fn terminal_login(&self) -> String {
        self.state.lock().expect("state").terminal_login.clone()
    }

    pub fn terminal_password(&self) -> String {
        self.state.lock().expect("state").terminal_password.clone()
    }

    pub fn account_id(&self) -> String {
        self.state.lock().expect("state").accounts[0].id.clone()
    }

    pub fn timeout_next_place(&self, deliver: bool) {
        self.state.lock().expect("state").next_place = NextPlace::Timeout { deliver };
    }

    pub fn drop_next_place(&self, deliver: bool) {
        self.state.lock().expect("state").next_place = NextPlace::Drop { deliver };
    }

    pub fn drop_connections(&self) {
        let _ = self
            .state
            .lock()
            .expect("state")
            .control
            .send(Control::Close);
    }

    pub fn emit(&self, event: Value) {
        let _ = self
            .state
            .lock()
            .expect("state")
            .control
            .send(Control::Event(event));
    }

    pub fn omit_fill_costs(&self, commission: Option<f64>, swap: Option<f64>) {
        self.state.lock().expect("state").fill_costs = Some((commission, swap));
    }

    pub fn omit_close_costs(&self, commission: Option<f64>, swap: Option<f64>) {
        self.state.lock().expect("state").close_costs = Some((commission, swap));
    }

    pub fn off_grid_fill_price(&self, price: f64) {
        self.state.lock().expect("state").fill_price_override = Some(price);
    }

    pub fn non_finite_next_place(&self) {
        self.state.lock().expect("state").non_finite_next_place = true;
    }

    pub fn refuse_next_place(&self, reason: &str) {
        self.state.lock().expect("state").refuse = Some(reason.to_owned());
    }

    /// Close a position on the venue side without the adapter seeing the
    /// request or answer (for example while the socket is down).
    pub fn close_at_venue(&self, position_id: &str, lots: f64) -> Value {
        match handle_close(
            &self.state,
            0,
            &json!({ "position_id": position_id, "lots": lots }),
        ) {
            Action::Reply(value) => value,
            _ => panic!("unexpected close action"),
        }
    }

    /// Shift every recorded deal timestamp, so a later `deals` poll reports
    /// the same executions with a different timestamp than the immediate ack.
    pub fn shift_deal_timestamps(&self, seconds: i64) {
        let mut state = self.state.lock().expect("state");
        for deal in &mut state.deals {
            if let Some(ts) = deal.get("ts").and_then(Value::as_i64) {
                deal["ts"] = json!(ts + seconds);
            }
        }
    }

    pub fn traffic(&self) -> Vec<String> {
        self.state.lock().expect("state").traffic.clone()
    }

    pub fn traffic_text(&self) -> String {
        self.traffic().join("\n")
    }

    pub fn saw_method(&self, method: &str) -> bool {
        self.traffic().iter().any(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|value| {
                    value
                        .get("method")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .as_deref()
                == Some(method)
        })
    }

    pub async fn start(mode: AccountingMode) -> (Self, String) {
        Self::serve(Self::new(mode)).await
    }

    pub async fn serve(fake: Self) -> (Self, String) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("addr");
        let served = Router::new()
            .route("/", any(upgrade))
            .with_state(fake.clone());
        tokio::spawn(async move {
            axum::serve(listener, served).await.expect("serve");
        });
        (fake, format!("ws://{address}"))
    }
}

async fn upgrade(AxumState(fake): AxumState<FakeGateway>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| converse(socket, fake))
}

async fn send(socket: &mut WebSocket, state: &Arc<Mutex<State>>, text: String) {
    state.lock().expect("state").traffic.push(text.clone());
    let _ = socket.send(Message::Text(text.into())).await;
}

async fn converse(mut socket: WebSocket, fake: FakeGateway) {
    let state = fake.state.clone();
    let mut control = state.lock().expect("state").control.subscribe();
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else { break };
                let Message::Text(text) = message else { continue };
                state.lock().expect("state").traffic.push(text.to_string());
                let Ok(request) = serde_json::from_str::<Value>(&text) else { continue };
                let id = request.get("id").and_then(Value::as_u64).unwrap_or(0);
                let method = request.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
                let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
                let override_action = {
                    let mut s = state.lock().expect("state");
                    if let Some(index) = s
                        .raw_overrides
                        .iter()
                        .position(|(name, _)| name == &method)
                    {
                        let (_, raw) = s.raw_overrides.remove(index);
                        Some(Action::Raw(raw.replace("{id}", &id.to_string())))
                    } else if let Some(index) = s
                        .result_overrides
                        .iter()
                        .position(|(name, _)| name == &method)
                    {
                        let (_, result) = s.result_overrides.remove(index);
                        Some(ok(id, result))
                    } else {
                        None
                    }
                };
                let action = override_action.unwrap_or_else(|| handle(&state, &method, id, &params));
                match action {
                    Action::Reply(value) => send(&mut socket, &state, value.to_string()).await,
                    Action::Raw(text) => send(&mut socket, &state, text).await,
                    Action::None => {}
                    Action::Close => {
                        let _ = socket.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
            control_message = control.recv() => {
                match control_message {
                    Ok(Control::Event(event)) => send(&mut socket, &state, event.to_string()).await,
                    Ok(Control::Close) => {
                        let _ = socket.send(Message::Close(None)).await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    }
}

enum Action {
    Reply(Value),
    Raw(String),
    None,
    Close,
}

fn ok(id: u64, result: Value) -> Action {
    Action::Reply(json!({ "id": id, "ok": true, "result": result }))
}

fn error(id: u64, code: &str, message: &str) -> Action {
    Action::Reply(json!({
        "id": id,
        "ok": false,
        "error": { "code": code, "message": message }
    }))
}

fn handle(state: &Arc<Mutex<State>>, method: &str, id: u64, params: &Value) -> Action {
    match method {
        "hello" => {
            let state = state.lock().expect("state");
            let sent = params.get("token").and_then(Value::as_str);
            if sent != Some(state.token.as_str()) {
                if state.echo_token_on_auth {
                    return error(
                        id,
                        "auth",
                        &format!("the gateway refused the token {}", sent.unwrap_or_default()),
                    );
                }
                return error(id, "auth", "the gateway refused the token");
            }
            let accounts: Vec<Value> = state
                .accounts
                .iter()
                .map(|account| {
                    json!({
                        "id": account.id,
                        "label": account.label,
                        "currency": account.currency,
                        "mode": match account.mode {
                            AccountingMode::Hedging => "hedging",
                            AccountingMode::Netting => "netting",
                        },
                        "environment": account.environment,
                        "capabilities": account.capabilities
                    })
                })
                .collect();
            let version = state.version.clone();
            if version.is_null() {
                ok(id, json!({ "accounts": accounts }))
            } else {
                ok(id, json!({ "version": version, "accounts": accounts }))
            }
        }
        "symbols" => {
            let state = state.lock().expect("state");
            ok(id, json!({ "symbols": state.symbols }))
        }
        "snapshot" => {
            let state = state.lock().expect("state");
            ok(
                id,
                json!({
                    "as_of": now(),
                    "balance": state.balance,
                    "positions": state.positions,
                    "orders": state.orders
                }),
            )
        }
        "deals" => {
            let since = params.get("since").and_then(Value::as_i64).unwrap_or(0);
            let state = state.lock().expect("state");
            let deals: Vec<Value> = state
                .deals
                .iter()
                .filter(|deal| deal.get("ts").and_then(Value::as_i64).unwrap_or(0) >= since)
                .cloned()
                .collect();
            ok(id, json!({ "deals": deals }))
        }
        "place" => handle_place(state, id, params),
        "modify" => handle_modify(state, id, params),
        "cancel" => handle_cancel(state, id, params),
        "close" => handle_close(state, id, params),
        "candles" | "ticks" => error(id, "not_supported", "this gateway has no market history"),
        _ => error(id, "rejected", "unknown gateway method"),
    }
}

fn handle_place(state: &Arc<Mutex<State>>, id: u64, params: &Value) -> Action {
    let mut s = state.lock().expect("state");
    if let Some(reason) = s.refuse.take() {
        return ok(id, json!({ "outcome": "rejected", "reason": reason }));
    }
    let key = params
        .get("client_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let intent = params.get("intent").cloned().unwrap_or(Value::Null);
    if let Some((seen_intent, reply)) = s.seen.get(&key) {
        if *seen_intent == intent {
            return ok(id, reply.clone());
        }
        return error(
            id,
            "idempotency_reuse_mismatch",
            "the client id was used for another order",
        );
    }
    let next = s.next_place;
    if matches!(next, NextPlace::Timeout { .. } | NextPlace::Drop { .. }) {
        s.next_place = NextPlace::Reply;
    }
    if s.non_finite_next_place {
        s.non_finite_next_place = false;
        let raw = format!(
            "{{\"id\":{id},\"ok\":true,\"result\":{{\"outcome\":\"accepted\",\
             \"order_id\":\"bad-num\",\"status\":\"filled\",\"filled_price\":1e999,\
             \"position_id\":\"bad-pos\",\"ts\":{}}}}}",
            now()
        );
        return Action::Raw(raw);
    }
    let lots = intent.get("lots").and_then(Value::as_f64).unwrap_or(0.0);
    if !lots.is_finite() || lots <= 0.0 {
        return ok(
            id,
            json!({ "outcome": "rejected", "reason": "`lots` must be positive" }),
        );
    }
    let symbol = intent
        .get("symbol")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(_spec) = s
        .symbols
        .iter()
        .find(|row| row.get("symbol").and_then(Value::as_str) == Some(symbol.as_str()))
    else {
        return ok(
            id,
            json!({
                "outcome": "rejected",
                "reason": format!("the gateway does not list {symbol}")
            }),
        );
    };
    let side = intent
        .get("side")
        .and_then(Value::as_str)
        .unwrap_or("buy")
        .to_owned();
    let kind = intent
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("market")
        .to_owned();
    let ts = now();
    let mut result = if kind == "market" {
        let mode = s.accounts[0].mode;
        let fill =
            s.fill_price_override
                .unwrap_or_else(|| if side == "buy" { 1.1002 } else { 1.1000 });
        s.next_order += 1;
        let order_id = s.next_order.to_string();
        let position_id: String;
        let resulting_position = if mode == AccountingMode::Hedging {
            s.next_position += 1;
            position_id = s.next_position.to_string();
            let position = json!({
                "id": position_id,
                "symbol": symbol,
                "side": side,
                "lots": lots,
                "entry": fill,
                "stop": intent.get("stop").cloned().unwrap_or(Value::Null),
                "take": intent.get("take").cloned().unwrap_or(Value::Null),
                "opened_at": ts
            });
            s.positions.push(position.clone());
            position
        } else {
            let existing = s
                .positions
                .iter()
                .position(|row| row.get("symbol").and_then(Value::as_str) == Some(symbol.as_str()));
            match existing {
                None => {
                    s.next_position += 1;
                    position_id = s.next_position.to_string();
                    let position = json!({
                        "id": position_id,
                        "symbol": symbol,
                        "side": side,
                        "lots": lots,
                        "entry": fill,
                        "stop": intent.get("stop").cloned().unwrap_or(Value::Null),
                        "take": intent.get("take").cloned().unwrap_or(Value::Null),
                        "opened_at": ts
                    });
                    s.positions.push(position.clone());
                    position
                }
                Some(index) => {
                    let old = s.positions[index].clone();
                    position_id = old["id"].as_str().unwrap_or_default().to_owned();
                    let old_side = old["side"].as_str().unwrap_or("buy");
                    let old_lots = old["lots"].as_f64().unwrap_or(0.0);
                    if old_side == side {
                        let mut next = old.clone();
                        next["lots"] = json!(old_lots + lots);
                        let old_entry = old["entry"].as_f64().unwrap_or(fill);
                        next["entry"] =
                            json!((old_entry * old_lots + fill * lots) / (old_lots + lots));
                        s.positions[index] = next.clone();
                        next
                    } else if old_lots > lots + 1e-9 {
                        let mut next = old.clone();
                        next["lots"] = json!(old_lots - lots);
                        s.positions[index] = next.clone();
                        next
                    } else if (old_lots - lots).abs() <= 1e-9 {
                        s.positions.remove(index);
                        json!({
                            "id": position_id,
                            "symbol": symbol,
                            "side": old_side,
                            "lots": 0.0,
                            "entry": old["entry"],
                            "stop": old.get("stop").cloned().unwrap_or(Value::Null),
                            "take": old.get("take").cloned().unwrap_or(Value::Null),
                            "opened_at": old["opened_at"]
                        })
                    } else {
                        let mut next = old.clone();
                        next["side"] = json!(side);
                        next["lots"] = json!(lots - old_lots);
                        next["entry"] = json!(fill);
                        s.positions[index] = next.clone();
                        next
                    }
                }
            }
        };
        let order = json!({
            "id": order_id,
            "symbol": symbol,
            "side": side,
            "kind": kind,
            "lots": lots,
            "price": Value::Null,
            "stop": intent.get("stop").cloned().unwrap_or(Value::Null),
            "take": intent.get("take").cloned().unwrap_or(Value::Null),
            "status": "filled",
            "created_at": ts,
            "filled_at": ts,
            "idempotency_key": key
        });
        s.orders.push(order.clone());
        s.next_deal += 1;
        let deal_id = format!("deal-{}", s.next_deal);
        let (commission, swap) = s.fill_costs.unwrap_or((Some(0.0), Some(0.0)));
        let mut deal = Map::new();
        deal.insert("id".to_owned(), json!(deal_id));
        deal.insert("client_id".to_owned(), json!(key));
        deal.insert("order_id".to_owned(), json!(order_id));
        deal.insert("position_id".to_owned(), json!(position_id));
        deal.insert("symbol".to_owned(), json!(symbol));
        deal.insert("side".to_owned(), json!(side));
        deal.insert("kind".to_owned(), json!("entry"));
        deal.insert("price".to_owned(), json!(fill));
        deal.insert("lots".to_owned(), json!(lots));
        opt(&mut deal, "commission", commission);
        opt(&mut deal, "swap", swap);
        deal.insert("ts".to_owned(), json!(ts));
        s.deals.push(Value::Object(deal));
        let mut reply = Map::new();
        reply.insert("outcome".to_owned(), json!("accepted"));
        reply.insert("order_id".to_owned(), json!(order_id));
        reply.insert("status".to_owned(), json!("filled"));
        reply.insert("filled_price".to_owned(), json!(fill));
        reply.insert("filled_lots".to_owned(), json!(lots));
        reply.insert("position_id".to_owned(), json!(position_id));
        reply.insert("position".to_owned(), resulting_position);
        reply.insert("order".to_owned(), order);
        opt(&mut reply, "commission", commission);
        opt(&mut reply, "swap", swap);
        reply.insert("ts".to_owned(), json!(ts));
        Value::Object(reply)
    } else {
        s.next_order += 1;
        let order_id = s.next_order.to_string();
        let price = intent.get("price").cloned().unwrap_or(Value::Null);
        let order = json!({
            "id": order_id,
            "symbol": symbol,
            "side": side,
            "kind": kind,
            "lots": lots,
            "price": price,
            "stop": intent.get("stop").cloned().unwrap_or(Value::Null),
            "take": intent.get("take").cloned().unwrap_or(Value::Null),
            "status": "working",
            "created_at": ts,
            "filled_at": Value::Null,
            "idempotency_key": key
        });
        s.orders.push(order.clone());
        let mut reply = Map::new();
        reply.insert("outcome".to_owned(), json!("accepted"));
        reply.insert("order_id".to_owned(), json!(order_id));
        reply.insert("status".to_owned(), json!("working"));
        reply.insert("order".to_owned(), order);
        Value::Object(reply)
    };
    if let Some(obj) = result.as_object_mut() {
        if let Some(order) = obj.get("order") {
            s.seen
                .insert(key.clone(), (intent, Value::Object(obj.clone())));
            let _ = order;
        }
    }
    match next {
        NextPlace::Reply => ok(id, result),
        NextPlace::Timeout { deliver } => {
            if !deliver {
                // Undo the booked order so reconciliation sees nothing.
                if let Some(order_id) = result.get("order_id").and_then(Value::as_str) {
                    s.orders
                        .retain(|row| row.get("id").and_then(Value::as_str) != Some(order_id));
                }
                if let Some(position_id) = result.get("position_id").and_then(Value::as_str) {
                    let old = s.positions.clone();
                    s.positions
                        .retain(|row| row.get("id").and_then(Value::as_str) != Some(position_id));
                    if s.positions.is_empty() && !old.is_empty() {
                        // Hedging undo is enough for the shared suite's first unknown.
                    }
                }
                s.deals.retain(|deal| {
                    deal.get("client_id").and_then(Value::as_str) != Some(key.as_str())
                });
                s.seen.remove(&key);
            }
            Action::None
        }
        NextPlace::Drop { deliver } => {
            if !deliver {
                s.seen.remove(&key);
            }
            Action::Close
        }
    }
}

fn handle_modify(state: &Arc<Mutex<State>>, id: u64, params: &Value) -> Action {
    let mut s = state.lock().expect("state");
    let order_id = params
        .get("order_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let patch = params.get("patch").cloned().unwrap_or_else(|| json!({}));
    let Some(order) = s
        .orders
        .iter_mut()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(order_id))
    else {
        return error(id, "unknown_order", "no such order");
    };
    if let Some(obj) = order.as_object_mut() {
        for field in ["price", "stop", "take", "lots"] {
            if let Some(value) = patch.get(field) {
                if !value.is_null() {
                    obj.insert(field.to_owned(), value.clone());
                }
            }
        }
    }
    ok(id, json!({ "outcome": "accepted" }))
}

fn handle_cancel(state: &Arc<Mutex<State>>, id: u64, params: &Value) -> Action {
    let mut s = state.lock().expect("state");
    let order_id = params
        .get("order_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(order) = s
        .orders
        .iter_mut()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(order_id))
    else {
        return error(id, "unknown_order", "no such order");
    };
    if order.get("status").and_then(Value::as_str) != Some("working") {
        return ok(
            id,
            json!({ "outcome": "rejected", "reason": "order is not working" }),
        );
    }
    order["status"] = json!("cancelled");
    ok(id, json!({ "outcome": "accepted", "ts": now() }))
}

fn handle_close(state: &Arc<Mutex<State>>, id: u64, params: &Value) -> Action {
    let mut s = state.lock().expect("state");
    let position_id = params
        .get("position_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let lots = params.get("lots").and_then(Value::as_f64).unwrap_or(0.0);
    let Some(index) = s
        .positions
        .iter()
        .position(|row| row.get("id").and_then(Value::as_str) == Some(position_id.as_str()))
    else {
        return error(id, "unknown_order", "no such position");
    };
    let position = s.positions[index].clone();
    let open = position.get("lots").and_then(Value::as_f64).unwrap_or(0.0);
    if !lots.is_finite() || lots <= 0.0 {
        return ok(
            id,
            json!({ "outcome": "rejected", "reason": "`lots` must be positive" }),
        );
    }
    if lots > open + 1e-9 {
        return ok(
            id,
            json!({ "outcome": "rejected", "reason": "the close is larger than the position" }),
        );
    }
    let partial_allowed = s.accounts[0]
        .capabilities
        .get("partial_close")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let full = (open - lots).abs() <= 1e-9;
    if !full && !partial_allowed {
        return ok(
            id,
            json!({ "outcome": "rejected", "reason": "this gateway cannot partially close" }),
        );
    }
    let side = position
        .get("side")
        .and_then(Value::as_str)
        .unwrap_or("buy");
    let price = if side == "buy" { 1.1000 } else { 1.1002 };
    let symbol = position
        .get("symbol")
        .and_then(Value::as_str)
        .unwrap_or("EURUSD");
    let ts = now();
    if full {
        s.positions.remove(index);
    } else {
        s.positions[index]["lots"] = json!(open - lots);
    }
    let (commission, swap) = s.close_costs.unwrap_or((Some(0.0), Some(0.0)));
    s.next_deal += 1;
    let mut deal = Map::new();
    deal.insert("id".to_owned(), json!(format!("deal-{}", s.next_deal)));
    deal.insert("client_id".to_owned(), Value::Null);
    deal.insert(
        "order_id".to_owned(),
        json!(format!("close-{}", s.next_deal)),
    );
    deal.insert("position_id".to_owned(), json!(position_id));
    deal.insert("symbol".to_owned(), json!(symbol));
    deal.insert(
        "side".to_owned(),
        json!(if side == "buy" { "sell" } else { "buy" }),
    );
    deal.insert(
        "kind".to_owned(),
        json!(if full { "exit" } else { "partial" }),
    );
    deal.insert("price".to_owned(), json!(price));
    deal.insert("lots".to_owned(), json!(lots));
    opt(&mut deal, "commission", commission);
    opt(&mut deal, "swap", swap);
    deal.insert("ts".to_owned(), json!(ts));
    s.deals.push(Value::Object(deal));
    let mut reply = Map::new();
    reply.insert("outcome".to_owned(), json!("accepted"));
    reply.insert("position_id".to_owned(), json!(position_id));
    reply.insert("price".to_owned(), json!(price));
    reply.insert("lots".to_owned(), json!(lots));
    reply.insert(
        "reason".to_owned(),
        json!(if full { "full" } else { "partial" }),
    );
    opt(&mut reply, "commission", commission);
    opt(&mut reply, "swap", swap);
    reply.insert("ts".to_owned(), json!(ts));
    ok(id, Value::Object(reply))
}

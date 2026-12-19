//! Broker gateway protocol v1 (docs/ROADMAP.md → 72.3,
//! docs/design/BROKER_GATEWAY.md §2–§5, docs/gateway-v1.schema.json).
//!
//! One connection, JSON messages, every request has an `id` and every answer
//! repeats it; events have no `id`. This module is the pure wire type set and
//! the validation of an untrusted answer: finite numbers, positive prices on
//! the symbol's tick grid and lots on its lot grid. No I/O and no credentials,
//! so it builds for `wasm32` and can be shared by the adapter and tests.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::broker::{
    AccountingMode, Balance, BrokerError, Order, OrderIntent, OrderPatch, OrderStatus, Position,
    Side,
};
use crate::journal::FillKind;

/// The one protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// `{"method":"hello","id":1,"params":{...}}`. The token travels only here.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub method: String,
    pub id: u64,
    #[serde(default)]
    pub params: serde_json::Value,
}

fn redacted_params(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(key, entry)| {
                    let redacted = if key.eq_ignore_ascii_case("token") {
                        serde_json::Value::String("[redacted]".to_owned())
                    } else {
                        redacted_params(entry)
                    };
                    (key.clone(), redacted)
                })
                .collect(),
        ),
        serde_json::Value::Array(rows) => {
            serde_json::Value::Array(rows.iter().map(redacted_params).collect())
        }
        other => other.clone(),
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("id", &self.id)
            .field("params", &redacted_params(&self.params))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

/// The request half of the schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Hello,
    Snapshot,
    Symbols,
    Place,
    Modify,
    Cancel,
    Close,
    Deals,
    Candles,
    Ticks,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloParams {
    pub version: u32,
    pub token: String,
}

impl std::fmt::Debug for HelloParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelloParams")
            .field("version", &self.version)
            .field("token", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloResult {
    pub version: u32,
    pub accounts: Vec<HelloAccount>,
}

/// Whether the gateway account is real money, a demo, or a contest account.
/// Required in `hello`; an omitted field is a malformed answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GatewayEnvironment {
    Demo,
    Live,
    Contest,
}

impl GatewayEnvironment {
    pub fn as_str(self) -> &'static str {
        match self {
            GatewayEnvironment::Demo => "demo",
            GatewayEnvironment::Live => "live",
            GatewayEnvironment::Contest => "contest",
        }
    }

    /// The environment an owner's account label attests: `demo` is demo,
    /// `live` is live, and `prop` is a contest/prop account.
    pub fn for_label(label: &str) -> Option<Self> {
        match label {
            "demo" => Some(GatewayEnvironment::Demo),
            "live" => Some(GatewayEnvironment::Live),
            "prop" => Some(GatewayEnvironment::Contest),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloAccount {
    pub id: String,
    pub label: String,
    pub currency: String,
    pub mode: AccountingMode,
    pub environment: GatewayEnvironment,
    #[serde(default)]
    pub capabilities: GatewayCapabilities,
}

/// The gateway's declared capabilities (§3); anything not declared is false
/// on the adapter's `Capabilities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayCapabilities {
    #[serde(default)]
    pub partial_close: bool,
    #[serde(default)]
    pub modify_sl_tp: bool,
    #[serde(default)]
    pub delivery: String,
    #[serde(default)]
    pub history_depth_days: u32,
    #[serde(default)]
    pub rate_limits: GatewayRateLimits,
    #[serde(default)]
    pub account_metrics: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayRateLimits {
    #[serde(default)]
    pub per_second: u32,
    #[serde(default)]
    pub per_minute: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotParams {
    pub account: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotResult {
    pub as_of: i64,
    pub balance: Balance,
    #[serde(default)]
    pub positions: Vec<Position>,
    #[serde(default)]
    pub orders: Vec<Order>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolsParams {
    pub account: String,
}

/// One spec row, snake_case on the wire as in the design table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewaySymbol {
    pub symbol: String,
    pub tick_size: f64,
    pub tick_value: f64,
    pub contract_size: f64,
    #[serde(default)]
    pub lot_step: f64,
    #[serde(default)]
    pub min_lot: f64,
    #[serde(default)]
    pub max_lot: f64,
    #[serde(default)]
    pub min_stop: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolsResult {
    #[serde(default)]
    pub symbols: Vec<GatewaySymbol>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceParams {
    pub account: String,
    pub client_id: String,
    pub intent: OrderIntent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaceResult {
    pub outcome: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub order_id: Option<String>,
    #[serde(default)]
    pub status: Option<OrderStatus>,
    #[serde(default)]
    pub filled_price: Option<f64>,
    #[serde(default)]
    pub filled_lots: Option<f64>,
    #[serde(default)]
    pub position_id: Option<String>,
    #[serde(default)]
    pub position: Option<Position>,
    #[serde(default)]
    pub order: Option<Order>,
    #[serde(default)]
    pub commission: Option<f64>,
    #[serde(default)]
    pub swap: Option<f64>,
    #[serde(default)]
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModifyParams {
    pub account: String,
    pub order_id: String,
    pub patch: OrderPatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CancelParams {
    pub account: String,
    pub order_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseParams {
    pub account: String,
    pub position_id: String,
    pub lots: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseResult {
    pub outcome: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub position_id: Option<String>,
    #[serde(default)]
    pub price: Option<f64>,
    #[serde(default)]
    pub lots: Option<f64>,
    #[serde(default)]
    pub commission: Option<f64>,
    #[serde(default)]
    pub swap: Option<f64>,
    #[serde(default)]
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DealsParams {
    pub account: String,
    pub since: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayDeal {
    pub id: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub order_id: Option<String>,
    pub position_id: String,
    pub symbol: String,
    pub side: Side,
    pub kind: String,
    pub price: f64,
    pub lots: f64,
    #[serde(default)]
    pub commission: Option<f64>,
    #[serde(default)]
    pub swap: Option<f64>,
    #[serde(default)]
    pub gross: Option<f64>,
    pub ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DealsResult {
    #[serde(default)]
    pub deals: Vec<GatewayDeal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandlesParams {
    pub account: String,
    pub symbol: String,
    #[serde(default)]
    pub timeframe: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicksParams {
    pub account: String,
    pub symbol: String,
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub count: Option<u32>,
}

/// Events have no `id`. Missing cost fields are `None`, which the adapter
/// turns into `costs_unknown = true`, never zero.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum GatewayEvent {
    Fill {
        order_id: String,
        #[serde(default)]
        position_id: Option<String>,
        symbol: String,
        side: Side,
        price: f64,
        lots: f64,
        #[serde(default)]
        commission: Option<f64>,
        #[serde(default)]
        swap: Option<f64>,
        ts: i64,
    },
    Close {
        position_id: String,
        price: f64,
        lots: f64,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        gross: Option<f64>,
        #[serde(default)]
        commission: Option<f64>,
        #[serde(default)]
        swap: Option<f64>,
        ts: i64,
    },
    Reject {
        #[serde(default)]
        idempotency_key: Option<String>,
        reason: String,
        ts: i64,
    },
    OrderChanged {
        #[serde(default)]
        order_id: Option<String>,
        #[serde(default)]
        idempotency_key: Option<String>,
        #[serde(default)]
        symbol: Option<String>,
        #[serde(default)]
        side: Option<Side>,
        #[serde(default)]
        kind: Option<crate::broker::OrderType>,
        #[serde(default)]
        lots: Option<f64>,
        #[serde(default)]
        price: Option<f64>,
        #[serde(default)]
        stop: Option<f64>,
        #[serde(default)]
        take: Option<f64>,
        #[serde(default)]
        status: Option<OrderStatus>,
        ts: i64,
    },
    PositionChanged {
        position: Position,
        ts: i64,
    },
    Disconnected {
        #[serde(default)]
        reason: Option<String>,
        ts: i64,
    },
    Reconnected {
        ts: i64,
    },
    Heartbeat {
        ts: i64,
    },
}

/// The validated symbol universe of one gateway. Untrusted answers are checked
/// against it before they touch the adapter's book (§5).
#[derive(Debug, Clone, Default)]
pub struct GatewaySpecs {
    by_symbol: HashMap<String, GatewaySymbol>,
}

fn bad(message: impl Into<String>) -> BrokerError {
    BrokerError::Rejected(message.into())
}

impl GatewaySymbol {
    fn check(&self) -> Result<(), BrokerError> {
        let name = self.symbol.trim();
        if name.is_empty() {
            return Err(bad("the gateway sent a symbol without a name"));
        }
        for (field, value) in [
            ("tick_size", self.tick_size),
            ("tick_value", self.tick_value),
            ("contract_size", self.contract_size),
            ("lot_step", self.lot_step),
            ("min_lot", self.min_lot),
            ("max_lot", self.max_lot),
            ("min_stop", self.min_stop),
        ] {
            if !value.is_finite() {
                return Err(bad(format!(
                    "the gateway sent a non-finite {field} for {name}"
                )));
            }
        }
        if self.tick_size <= 0.0
            || self.tick_value <= 0.0
            || self.contract_size <= 0.0
            || self.lot_step <= 0.0
        {
            return Err(bad(format!("the gateway sent an unusable spec for {name}")));
        }
        if self.min_lot < 0.0
            || self.max_lot < 0.0
            || self.min_stop < 0.0
            || (self.max_lot > 0.0 && self.max_lot < self.min_lot)
        {
            return Err(bad(format!("the gateway sent an unusable spec for {name}")));
        }
        Ok(())
    }
}

impl GatewaySpecs {
    pub fn new(symbols: Vec<GatewaySymbol>) -> Result<Self, BrokerError> {
        let mut by_symbol = HashMap::new();
        for symbol in symbols {
            symbol.check()?;
            let key = symbol.symbol.trim().to_ascii_uppercase();
            if by_symbol.insert(key.clone(), symbol).is_some() {
                return Err(bad(format!(
                    "the gateway listed the symbol {key} more than once"
                )));
            }
        }
        Ok(Self { by_symbol })
    }

    pub fn get(&self, symbol: &str) -> Option<&GatewaySymbol> {
        self.by_symbol.get(&symbol.trim().to_ascii_uppercase())
    }

    pub fn symbols(&self) -> impl Iterator<Item = &GatewaySymbol> {
        self.by_symbol.values()
    }

    fn require(&self, symbol: &str) -> Result<&GatewaySymbol, BrokerError> {
        self.get(symbol)
            .ok_or_else(|| bad(format!("the gateway sent an unknown symbol {symbol:?}")))
    }

    /// A price must be finite, positive and on the symbol's tick grid.
    pub fn price(&self, symbol: &str, price: f64) -> Result<f64, BrokerError> {
        if !price.is_finite() {
            return Err(bad("the gateway sent a non-finite price"));
        }
        if price <= 0.0 {
            return Err(bad("the gateway sent a price that is not positive"));
        }
        let spec = self.require(symbol)?;
        if spec.tick_size > 0.0 {
            let ticks = price / spec.tick_size;
            if (ticks - ticks.round()).abs() > 1e-5 {
                return Err(bad(format!(
                    "the gateway sent a price off the tick grid for {symbol}"
                )));
            }
        }
        Ok(price)
    }

    /// Lots must be finite, positive and on the symbol's lot grid and limits.
    pub fn lots(&self, symbol: &str, lots: f64) -> Result<f64, BrokerError> {
        if !lots.is_finite() {
            return Err(bad("the gateway sent non-finite lots"));
        }
        if lots <= 0.0 {
            return Err(bad("the gateway sent lots that are not positive"));
        }
        let spec = self.require(symbol)?;
        if spec.lot_step > 0.0 {
            let steps = lots / spec.lot_step;
            if (steps - steps.round()).abs() > 1e-5 {
                return Err(bad(format!(
                    "the gateway sent lots off the lot grid for {symbol}"
                )));
            }
        }
        if spec.min_lot > 0.0 && lots + 1e-9 < spec.min_lot {
            return Err(bad(format!(
                "the gateway sent lots below the minimum for {symbol}"
            )));
        }
        if spec.max_lot > 0.0 && lots - 1e-9 > spec.max_lot {
            return Err(bad(format!(
                "the gateway sent lots above the maximum for {symbol}"
            )));
        }
        Ok(lots)
    }

    pub fn check_balance(&self, balance: &Balance) -> Result<(), BrokerError> {
        for (field, value) in [
            ("balance", balance.balance),
            ("equity", balance.equity),
            ("margin_used", balance.margin_used),
            ("free_margin", balance.free_margin),
        ] {
            if !value.is_finite() {
                return Err(bad(format!("the gateway sent a non-finite {field}")));
            }
        }
        Ok(())
    }

    pub fn check_position(&self, position: &Position) -> Result<(), BrokerError> {
        if position.id.trim().is_empty() {
            return Err(bad("the gateway sent a position without an id"));
        }
        self.lots(&position.symbol, position.lots)?;
        self.price(&position.symbol, position.entry)?;
        if let Some(stop) = position.stop {
            self.price(&position.symbol, stop)?;
        }
        if let Some(take) = position.take {
            self.price(&position.symbol, take)?;
        }
        Ok(())
    }

    pub fn check_order(&self, order: &Order) -> Result<(), BrokerError> {
        if order.id.trim().is_empty() {
            return Err(bad("the gateway sent an order without an id"));
        }
        self.lots(&order.symbol, order.lots)?;
        if let Some(price) = order.price {
            self.price(&order.symbol, price)?;
        }
        if let Some(stop) = order.stop {
            self.price(&order.symbol, stop)?;
        }
        if let Some(take) = order.take {
            self.price(&order.symbol, take)?;
        }
        Ok(())
    }

    pub fn check_snapshot(&self, snapshot: &SnapshotResult) -> Result<(), BrokerError> {
        self.check_balance(&snapshot.balance)?;
        for position in &snapshot.positions {
            self.check_position(position)?;
        }
        for order in &snapshot.orders {
            self.check_order(order)?;
        }
        Ok(())
    }

    pub fn check_cost(&self, name: &str, value: Option<f64>) -> Result<(), BrokerError> {
        if let Some(value) = value {
            if !value.is_finite() {
                return Err(bad(format!("the gateway sent a non-finite {name}")));
            }
        }
        Ok(())
    }

    pub fn check_place(
        &self,
        result: &PlaceResult,
        intent: &OrderIntent,
    ) -> Result<(), BrokerError> {
        self.lots(&intent.symbol, intent.lots)?;
        if let Some(price) = intent.price {
            self.price(&intent.symbol, price)?;
        }
        if let Some(stop) = intent.stop {
            self.price(&intent.symbol, stop)?;
        }
        if let Some(take) = intent.take {
            self.price(&intent.symbol, take)?;
        }
        if let Some(price) = result.filled_price {
            self.price(&intent.symbol, price)?;
        }
        let status = result.status.unwrap_or_else(|| {
            if result.filled_price.is_some() || result.position.is_some() {
                OrderStatus::Filled
            } else {
                OrderStatus::Working
            }
        });
        if status == OrderStatus::Filled && result.filled_lots.is_none() {
            return Err(bad("the gateway filled the order without filled_lots"));
        }
        if let Some(lots) = result.filled_lots {
            self.lots(&intent.symbol, lots)?;
            if lots > intent.lots + 1e-9 {
                return Err(bad("the gateway filled more lots than requested"));
            }
        }
        if let Some(position) = &result.position {
            if !position
                .symbol
                .trim()
                .eq_ignore_ascii_case(intent.symbol.trim())
            {
                return Err(bad("the gateway sent a position for another symbol"));
            }
            self.check_position(position)?;
        }
        if let Some(order) = &result.order {
            if !order
                .symbol
                .trim()
                .eq_ignore_ascii_case(intent.symbol.trim())
            {
                return Err(bad("the gateway sent an order for another symbol"));
            }
            self.check_order(order)?;
        }
        self.check_cost("commission", result.commission)?;
        self.check_cost("swap", result.swap)?;
        Ok(())
    }

    pub fn check_close(
        &self,
        symbol: &str,
        result: &CloseResult,
        expected_lots: f64,
    ) -> Result<(), BrokerError> {
        let price = result
            .price
            .ok_or_else(|| bad("the gateway closed a position without a price"))?;
        self.price(symbol, price)?;
        let lots = result
            .lots
            .ok_or_else(|| bad("the gateway closed a position without lots"))?;
        self.lots(symbol, lots)?;
        if (lots - expected_lots).abs() > 1e-9 {
            return Err(bad(
                "the gateway closed a different amount of lots than requested",
            ));
        }
        self.check_cost("commission", result.commission)?;
        self.check_cost("swap", result.swap)?;
        Ok(())
    }

    pub fn check_deal(&self, deal: &GatewayDeal) -> Result<(), BrokerError> {
        if deal.id.trim().is_empty() {
            return Err(bad("the gateway sent a deal without an id"));
        }
        if deal.position_id.trim().is_empty() {
            return Err(bad("the gateway sent a deal without a position id"));
        }
        // oc-core has no clock (crate guard): reject non-positive times and
        // anything past 2100 as implausible instead of reading the wall clock.
        const DEAL_MAX_SECONDS: i64 = 4_102_444_800;
        if deal.ts <= 0 || deal.ts > DEAL_MAX_SECONDS {
            return Err(bad("the gateway sent a deal with an implausible time"));
        }
        fill_kind(&deal.kind)?;
        self.price(&deal.symbol, deal.price)?;
        self.lots(&deal.symbol, deal.lots)?;
        self.check_cost("commission", deal.commission)?;
        self.check_cost("swap", deal.swap)?;
        if let Some(gross) = deal.gross {
            if !gross.is_finite() {
                return Err(bad("the gateway sent a non-finite gross"));
            }
        }
        Ok(())
    }
}

/// `"entry"` / `"add"` / `"partial"` / `"exit"` → `FillKind`.
pub fn fill_kind(name: &str) -> Result<FillKind, BrokerError> {
    match name {
        "entry" => Ok(FillKind::Entry),
        "add" => Ok(FillKind::Add),
        "partial" => Ok(FillKind::Partial),
        "exit" => Ok(FillKind::Exit),
        other => Err(bad(format!(
            "the gateway sent an unknown deal kind {other:?}"
        ))),
    }
}
